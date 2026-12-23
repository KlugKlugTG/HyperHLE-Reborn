/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
package org.touchhle.android;

import android.Manifest;
import android.annotation.SuppressLint;
import android.content.pm.PackageManager;
import android.graphics.ImageFormat;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaRecorder;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.util.Log;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.ShortBuffer;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;


/**
 * Real host camera & microphone access for the emulated iOS apps.
 *
 * Called from Rust (src/android_media.rs) via JNI static methods. Every
 * method degrades gracefully: if the permission is missing, the hardware is
 * absent, or anything throws, the callers get "not available" results instead
 * of crashes, so emulated apps see an honest "no camera / no mic" device.
 */
public class HostMedia {
    private static final String TAG = "HostMedia";

    /** Most recent still photo (JPEG bytes), filled by takePhoto(). */
    private static byte[] lastPhoto = null;

    // ------------------------------------------------------------------
    // Microphone state
    // ------------------------------------------------------------------
    private static final Object MIC_LOCK = new Object();
    private static AudioRecord micRecord = null;
    private static boolean micStarting = false;
    private static boolean micWanted = false;
    private static boolean micPermissionRequested = false;
    private static int micGeneration = 0;
    private static volatile boolean micRunning = false;
    private static volatile String micState = "idle";
    public static final int MIC_SAMPLE_RATE = 44100;
    private static final int MIC_CHUNK_FRAMES = 256;
    private static long micLastAttempt = 0;
    // A FIFO rather than a repeatedly returned "latest chunk". Java and Rust
    // poll at different rates; every captured sample must be delivered once.
    private static final short[] micFifo = new short[MIC_SAMPLE_RATE * 2];
    private static int micHead = 0, micCount = 0;
    private static long micFrames = 0, micDropped = 0, micNonzero = 0;
    private static int micPeak = 0, micRate = 0;

    // ------------------------------------------------------------------
    // Permissions (blocking on the SDL thread, resolved on the UI thread)
    // ------------------------------------------------------------------

    private static boolean hasPermission(String permission) {
        android.app.Activity act = MainActivity.getActivity();
        if (act == null) {
            Log.w(TAG, "hasPermission(" + permission + "): no Activity");
            return false;
        }
        // Activity.checkSelfPermission() is API 23+ and minSdkVersion is 21.
        if (android.os.Build.VERSION.SDK_INT < 23) {
            return act.checkPermission(permission,
                    android.os.Process.myPid(),
                    android.os.Process.myUid()) == PackageManager.PERMISSION_GRANTED;
        }
        return act.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    /** Request permissions and block until answered (or timeout). */
    private static boolean ensurePermissions(String[] permissions) {
        android.app.Activity act = MainActivity.getActivity();
        if (act == null) {
            return false;
        }
        boolean missing = false;
        for (String p : permissions) {
            if (!hasPermission(p)) {
                missing = true;
                break;
            }
        }
        if (!missing) {
            return true;
        }
        final AtomicReference<Boolean> granted = new AtomicReference<Boolean>(Boolean.FALSE);
        try {
            // Activity.requestPermissions must run on the UI thread; SDL
            // calls arrive on the native thread, so hop over first.
            act.runOnUiThread(new Runnable() {
                public void run() {
                    act.requestPermissions(permissions, 0x484D); // "HM"
                }
            });
            // Poll until the dialog is answered  -  the system updates the
            // grant state regardless of the callback, so polling
            // checkSelfPermission for up to 15 seconds is robust.
            for (int i = 0; i < 300; i++) {
                Thread.sleep(50);
                boolean all = true;
                for (String p : permissions) {
                    if (!hasPermission(p)) {
                        all = false;
                        break;
                    }
                }
                if (all) {
                    granted.set(Boolean.TRUE);
                    break;
                }
            }
        } catch (Throwable t) {
            Log.e(TAG, "ensurePermissions failed", t);
        }
        return granted.get();
    }

    // ------------------------------------------------------------------
    // Camera
    // ------------------------------------------------------------------

    /** Whether a camera with the given facing exists AND we can use it. */
    @SuppressLint("MissingPermission")
    public static boolean hasCamera(final boolean front) {
        final String which = front ? "front" : "rear";
        android.app.Activity act = MainActivity.getActivity();
        if (act == null) {
            Log.w(TAG, "hasCamera(" + which + "): no Activity");
            return false;
        }
        if (android.os.Build.VERSION.SDK_INT < 21) {
            Log.w(TAG, "hasCamera(" + which + "): Camera2 needs API 21+");
            return false;
        }
        try {
            // Pure hardware probe  -  NO permission request here. Games poll
            // availability during startup; the CAMERA permission dialog is
            // shown by takePhoto() when capture actually starts.
            CameraManager cm =
                    (CameraManager) act.getSystemService(android.content.Context.CAMERA_SERVICE);
            if (cm == null) {
                Log.w(TAG, "hasCamera(" + which + "): no CameraManager");
                return cameraFeature(act, front);
            }
            int seen = 0;
            for (String id : cm.getCameraIdList()) {
                seen++;
                CameraCharacteristics cc = cm.getCameraCharacteristics(id);
                Integer facing = cc.get(CameraCharacteristics.LENS_FACING);
                if (facing == null) {
                    continue;
                }
                boolean isFront = facing == CameraCharacteristics.LENS_FACING_FRONT;
                if (isFront == front) {
                    return true;
                }
            }
            Log.w(TAG, "hasCamera(" + which + "): none of the " + seen
                    + " host cameras faces that way");
        } catch (Throwable t) {
            // A Camera2 service that throws must not read as "this device has
            // no camera": fall back to the system feature flag.
            Log.e(TAG, "hasCamera(" + which + ") threw, using the feature flag", t);
            return cameraFeature(act, front);
        }
        return false;
    }

    /** System feature fallback for when Camera2 cannot answer at all. */
    private static boolean cameraFeature(android.content.Context ctx, boolean front) {
        String feature = front ? PackageManager.FEATURE_CAMERA_FRONT
                : PackageManager.FEATURE_CAMERA;
        boolean has = ctx.getPackageManager().hasSystemFeature(feature);
        Log.w(TAG, "cameraFeature(" + (front ? "front" : "rear") + ") = " + has);
        return has;
    }

    /**
     * Capture a still photo from the host camera and return JPEG bytes, or
     * null if unavailable. Blocks up to ~8 seconds.
     */
    @SuppressLint("MissingPermission")
    public static byte[] takePhoto(final boolean front) {
        final String which = front ? "front" : "rear";
        android.app.Activity act = MainActivity.getActivity();
        if (act == null || android.os.Build.VERSION.SDK_INT < 21) {
            Log.w(TAG, "takePhoto(" + which + "): no Activity or API < 21");
            return null;
        }
        try {
            if (!ensurePermissions(new String[] { Manifest.permission.CAMERA })) {
                Log.w(TAG, "takePhoto(" + which + "): CAMERA permission denied");
                return null;
            }
            CameraManager cm =
                    (CameraManager) act.getSystemService(android.content.Context.CAMERA_SERVICE);
            if (cm == null) {
                return null;
            }
            String cameraId = null;
            for (String id : cm.getCameraIdList()) {
                CameraCharacteristics cc = cm.getCameraCharacteristics(id);
                Integer facing = cc.get(CameraCharacteristics.LENS_FACING);
                if (facing == null) {
                    continue;
                }
                boolean isFront = facing == CameraCharacteristics.LENS_FACING_FRONT;
                if (isFront == front) {
                    cameraId = id;
                    break;
                }
            }
            if (cameraId == null) {
                Log.w(TAG, "takePhoto(" + which + "): no camera with that facing");
                return null;
            }
            final CountDownLatch done = new CountDownLatch(1);
            final AtomicReference<byte[]> photo = new AtomicReference<byte[]>(null);
            HandlerThread ht = new HandlerThread("HyperHLECamera");
            ht.start();
            final Handler handler = new Handler(ht.getLooper());

            final ImageReader reader =
                    ImageReader.newInstance(1280, 720, ImageFormat.JPEG, 2);
            reader.setOnImageAvailableListener(new ImageReader.OnImageAvailableListener() {
                @Override
                public void onImageAvailable(ImageReader r) {
                    Image image = null;
                    try {
                        image = r.acquireLatestImage();
                        if (image != null) {
                            ByteBuffer buf = image.getPlanes()[0].getBuffer();
                            byte[] data = new byte[buf.remaining()];
                            buf.get(data);
                            photo.set(data);
                        }
                    } catch (Throwable t) {
                        Log.e(TAG, "photo read failed", t);
                    } finally {
                        if (image != null) {
                            image.close();
                        }
                        done.countDown();
                    }
                }
            }, handler);

            final AtomicReference<CameraDevice> camRef =
                    new AtomicReference<CameraDevice>(null);
            cm.openCamera(cameraId, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(CameraDevice camera) {
                    camRef.set(camera);
                    try {
                    } catch (Throwable ignored) {
                    }
                    try {
                        CameraCaptureSession.StateCallback cb =
                                new CameraCaptureSession.StateCallback() {
                                    @Override
                                    public void onConfigured(
                                            CameraCaptureSession session) {
                                        try {
                                            CaptureRequest.Builder req = camera
                                                    .createCaptureRequest(
                                                            CameraDevice.TEMPLATE_STILL_CAPTURE);
                                            req.addTarget(reader.getSurface());
                                            req.set(CaptureRequest
                                                            .CONTROL_AF_MODE,
                                                    CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE);
                                            session.capture(req.build(), null, null);
                                        } catch (Throwable t) {
                                            Log.e(TAG, "capture failed", t);
                                            done.countDown();
                                        }
                                    }

                                    @Override
                                    public void onConfigureFailed(
                                            CameraCaptureSession session) {
                                        Log.e(TAG, "camera configure failed");
                                        done.countDown();
                                    }
                                };
                        camera.createCaptureSession(
                                java.util.Collections.singletonList(reader.getSurface()),
                                cb, handler);
                    } catch (Throwable t) {
                        Log.e(TAG, "createCaptureSession failed", t);
                        done.countDown();
                    }
                }

                @Override
                public void onDisconnected(CameraDevice camera) {
                    try {
                        camera.close();
                    } catch (Throwable ignored) {
                    }
                    done.countDown();
                }

                @Override
                public void onError(CameraDevice camera, int error) {
                    Log.e(TAG, "camera open error " + error);
                    try {
                        camera.close();
                    } catch (Throwable ignored) {
                    }
                    done.countDown();
                }
            }, handler);

            done.await(8, TimeUnit.SECONDS);
            try {
                CameraDevice cam = camRef.get();
                if (cam != null) {
                    cam.close();
                }
            } catch (Throwable ignored) {
            }
            ht.quitSafely();
            byte[] result = photo.get();
            if (result == null) {
                Log.w(TAG, "takePhoto(" + which + "): no frame within the timeout");
            } else {
                Log.i(TAG, "takePhoto(" + which + "): " + result.length + " JPEG bytes");
            }
            lastPhoto = result;
            return result;
        } catch (Throwable t) {
            Log.e(TAG, "takePhoto failed", t);
            return null;
        }
    }

    // ------------------------------------------------------------------
    // Microphone
    // ------------------------------------------------------------------

    /** Hardware availability is separate from permission and active capture. */
    public static boolean hasMicrophone() {
        android.app.Activity act = MainActivity.getActivity();
        if (act == null) return false;
        try {
            if (act.getPackageManager().hasSystemFeature(PackageManager.FEATURE_MICROPHONE)) {
                return true;
            }
            if (android.os.Build.VERSION.SDK_INT >= 23) {
                android.media.AudioManager audio = (android.media.AudioManager)
                        act.getSystemService(android.content.Context.AUDIO_SERVICE);
                return audio != null && audio.getDevices(
                        android.media.AudioManager.GET_DEVICES_INPUTS).length > 0;
            }
        } catch (Throwable t) {
            Log.w(TAG, "hasMicrophone failed", t);
        }
        return false;
    }

    /**
     * Request/start capture without blocking SDL or the Android UI thread.
     * Rust polls until this returns true. In particular, do NOT call
     * ensurePermissions on the main thread: waiting there prevents Android
     * from delivering the permission result.
     */
    @SuppressLint("MissingPermission")
    public static boolean startMic() {
        synchronized (MIC_LOCK) {
            micWanted = true;
            if (micRunning || micStarting) return true;
            long now = android.os.SystemClock.elapsedRealtime();
            if (micLastAttempt != 0 && now - micLastAttempt < 500) return true;
            micLastAttempt = now;
            micStarting = true;
            final int generation = micGeneration;
            new Handler(Looper.getMainLooper()).post(() -> startMicOnUi(generation));
            // The session has accepted an asynchronous capture request.
            // Keep the JNI backend selected while permission is pending;
            // readMicChunk retries and reports actual recording status.
            return true;
        }
    }

    @SuppressLint("MissingPermission")
    private static void startMicOnUi(int generation) {
        AudioRecord record = null;
        try {
            synchronized (MIC_LOCK) {
                if (generation != micGeneration || !micWanted) return;
            }
            android.app.Activity act = MainActivity.getActivity();
            if (act == null || !hasMicrophone()) {
                micState = "no-input-device";
                return;
            }
            if (!hasPermission(Manifest.permission.RECORD_AUDIO)) {
                boolean request;
                synchronized (MIC_LOCK) {
                    if (generation != micGeneration || !micWanted) return;
                    request = !micPermissionRequested;
                    micPermissionRequested = true;
                }
                if (request) {
                    micState = "waiting-for-RECORD_AUDIO";
                    Log.i(TAG, "Requesting RECORD_AUDIO for guest microphone");
                    act.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 0x484E);
                } else {
                    micState = "RECORD_AUDIO-not-yet-granted";
                }
                return;
            }

            // Perform all AudioRecord setup on a normal Android Java stack,
            // not the guest coroutine stack (ART CheckJNI on Android 14+).
            record = buildMicRecord();
            if (record == null) {
                micState = "AudioRecord-init-failed";
                return;
            }
            final AudioRecord active = record;
            synchronized (MIC_LOCK) {
                if (generation != micGeneration || !micWanted) return;
                micRecord = active;
                micRate = active.getSampleRate();
                micHead = micCount = 0;
                micFrames = micDropped = micNonzero = 0;
                micPeak = 0;
                micRunning = true;
                micState = "recording";
                Thread reader = new Thread(() -> captureMic(active, generation),
                        "HyperHLE-Mic");
                reader.start();
                record = null; // reader owns the record from here
            }
            Log.i(TAG, "Microphone started: " + micRate + " Hz, mono PCM16");
        } catch (Throwable t) {
            micState = "AudioRecord-start-failed";
            Log.e(TAG, "startMic failed", t);
        } finally {
            if (record != null) {
                synchronized (MIC_LOCK) {
                    if (micRecord == record) {
                        micRecord = null;
                        micRunning = false;
                    }
                }
                try { record.release(); } catch (Throwable ignored) {}
            }
            synchronized (MIC_LOCK) {
                if (generation == micGeneration) micStarting = false;
            }
        }
    }

    /** Try common hardware rates, but expose a single 44100 Hz stream to Rust. */
    @SuppressLint("MissingPermission")
    private static AudioRecord buildMicRecord() {
        int[] rates = {MIC_SAMPLE_RATE, 48000, 16000, 22050, 8000};
        for (int rate : rates) {
            AudioRecord record = null;
            boolean usable = false;
            try {
                int min = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT);
                if (min <= 0) continue;
                record = new AudioRecord(MediaRecorder.AudioSource.MIC, rate,
                        AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
                        Math.max(min * 2, MIC_CHUNK_FRAMES * 4));
                if (record.getState() != AudioRecord.STATE_INITIALIZED) continue;
                record.startRecording();
                if (record.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) continue;
                usable = true;
                return record;
            } catch (Throwable t) {
                Log.w(TAG, "AudioRecord failed at " + rate + " Hz", t);
            } finally {
                if (!usable && record != null) {
                    try { record.release(); } catch (Throwable ignored) {}
                }
            }
        }
        return null;
    }

    private static void captureMic(AudioRecord record, int generation) {
        short[] chunk = new short[MIC_CHUNK_FRAMES];
        int rate = record.getSampleRate();
        long phase = 0;
        try {
            android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_AUDIO);
        } catch (Throwable ignored) {}
        try {
            while (micRunning) {
                synchronized (MIC_LOCK) {
                    if (generation != micGeneration) break;
                }
                int n = record.read(chunk, 0, chunk.length);
                if (n < 0) {
                    Log.w(TAG, "AudioRecord.read failed: " + n);
                    break;
                }
                if (n == 0) {
                    Thread.sleep(5);
                    continue;
                }
                synchronized (MIC_LOCK) {
                    if (generation != micGeneration || !micRunning) break;
                    for (int i = 0; i < n; i++) {
                        short sample = chunk[i];
                        // Integer phase resampling preserves the average
                        // sample rate across Android read boundaries.
                        phase += MIC_SAMPLE_RATE;
                        while (phase >= rate) {
                            phase -= rate;
                            if (micCount == micFifo.length) {
                                micHead = (micHead + 1) % micFifo.length;
                                micCount--;
                                micDropped++;
                            }
                            micFifo[(micHead + micCount) % micFifo.length] = sample;
                            micCount++;
                            micFrames++;
                            if (sample != 0) micNonzero++;
                            micPeak = Math.max(micPeak, Math.abs((int) sample));
                        }
                    }
                }
            }
        } catch (Throwable t) {
            Log.e(TAG, "Microphone read failed", t);
        } finally {
            synchronized (MIC_LOCK) {
                if (micRecord == record) {
                    micRecord = null;
                    micRunning = false;
                    if (generation == micGeneration) micState = "capture-ended";
                }
            }
            try { record.stop(); } catch (Throwable ignored) {}
            try { record.release(); } catch (Throwable ignored) {}
        }
    }

    public static void stopMic() {
        AudioRecord active;
        synchronized (MIC_LOCK) {
            micWanted = false;
            micRunning = false;
            micStarting = false;
            micPermissionRequested = false;
            micLastAttempt = 0;
            micGeneration++;
            active = micRecord;
            micRecord = null;
            micHead = micCount = 0;
            micState = "idle";
        }
        // Unblock a pending read; the reader itself releases its AudioRecord.
        if (active != null) new Handler(Looper.getMainLooper()).post(() -> {
            try { active.stop(); } catch (Throwable ignored) {}
        });
    }

    public static String micDiagnostics() {
        synchronized (MIC_LOCK) {
            return "state=" + micState + " running=" + micRunning
                    + " nativeRate=" + micRate + " frames=" + micFrames
                    + " nonzero=" + micNonzero + " peak=" + micPeak
                    + " dropped=" + micDropped + " buffered=" + micCount;
        }
    }

    /**
     * One-line report of what this device/permission state currently allows.
     * Rust calls it once at startup (android_media::populate_jni_cache) and
     * logs the result, so a "no camera / no microphone" answer can be
     * attributed from the touchHLE log alone.
     */
    public static String diagnose() {
        StringBuilder sb = new StringBuilder();
        android.app.Activity act = MainActivity.getActivity();
        sb.append("activity=").append(act == null ? "NULL" : "ok");
        sb.append(" sdk=").append(android.os.Build.VERSION.SDK_INT);
        sb.append(" rear=").append(hasCamera(false));
        sb.append(" front=").append(hasCamera(true));
        sb.append(" mic=").append(hasMicrophone());
        sb.append(" cameraPerm=")
                .append(hasPermission(Manifest.permission.CAMERA));
        sb.append(" micPerm=")
                .append(hasPermission(Manifest.permission.RECORD_AUDIO));
        sb.append(" micRunning=").append(micRunning);
        return sb.toString();
    }

    /** Drain the samples captured since the last JNI read, exactly once. */
    public static short[] readMicChunk() {
        synchronized (MIC_LOCK) {
            if (micWanted && !micRunning) startMic();
            short[] out = new short[micCount];
            int first = Math.min(micCount, micFifo.length - micHead);
            System.arraycopy(micFifo, micHead, out, 0, first);
            System.arraycopy(micFifo, 0, out, first, micCount - first);
            micHead = (micHead + micCount) % micFifo.length;
            micCount = 0;
            return out;
        }
    }
}
