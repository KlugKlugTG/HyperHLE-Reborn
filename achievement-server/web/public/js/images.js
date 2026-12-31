// Makes pictures small before they are sent: WebP with up to 300 KB. Drawing
// them again also removes where and when they were taken.

const LIMIT = 300 * 1024;

async function load(file) {
    if ("createImageBitmap" in window) {
        try {
            return await createImageBitmap(file, { imageOrientation: "from-image" });
        } catch {
            // Some browsers know more kinds in <img>.
        }
    }
    const image = new Image();
    image.src = URL.createObjectURL(file);
    try {
        await image.decode();
    } catch {
        throw new Error("This browser can't open this picture");
    } finally {
        URL.revokeObjectURL(image.src);
    }
    return image;
}

function draw(image, width, height, square) {
    const canvas = document.createElement("canvas");
    Object.assign(canvas, { width, height });
    const context = canvas.getContext("2d");
    context.imageSmoothingQuality = "high";
    const [w, h] = [image.naturalWidth ?? image.width, image.naturalHeight ?? image.height];
    const side = Math.min(w, h);
    if (square) context.drawImage(image, (w - side) / 2, (h - side) / 2, side, side, 0, 0, width, height);
    else context.drawImage(image, 0, 0, width, height);
    return canvas;
}

async function encode(canvas, quality) {
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/webp", quality));
    // Browsers that can't do it send a PNG instead.
    if (blob?.type === "image/webp") return blob;
    const { encode } = await import("/vendor/webp.js");
    const pixels = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height);
    return encode(pixels, quality * 100);
}

/** `side` is the longest side in pixels. */
export async function shrink(file, side, square = false) {
    const image = await load(file);
    const [w, h] = [image.naturalWidth ?? image.width, image.naturalHeight ?? image.height];
    if (!w || !h) throw new Error("This picture is empty");
    let scale = Math.min(1, side / (square ? Math.min(w, h) : Math.max(w, h)));
    for (;;) {
        const size = (length) => Math.max(1, Math.round(length * scale));
        const short = size(Math.min(w, h));
        const canvas = draw(image, square ? short : size(w), square ? short : size(h), square);
        for (const quality of [0.86, 0.74, 0.6]) {
            const blob = await encode(canvas, quality);
            if (blob.size <= LIMIT) return blob;
        }
        scale *= 0.75;
    }
}

/** Lets the user choose one. */
export function choose() {
    return new Promise((resolve) => {
        const input = document.createElement("input");
        Object.assign(input, { type: "file", accept: "image/*" });
        input.onchange = () => resolve(input.files[0]);
        input.oncancel = () => resolve(undefined);
        input.click();
    });
}
