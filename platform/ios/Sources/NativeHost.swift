import SwiftUI
import UniformTypeIdentifiers
import UIKit

// MARK: - iOS 15 compatibility
//
// The deployment target is iOS 15.0 so that TrollStore devices (iOS 14.0-17.0)
// are covered as well as StikDebug ones (17.4+). Anything newer than iOS 15
// has to sit behind `#available`, including types such as `NavigationStack`
// that would otherwise fail to resolve at all.

/// `NavigationStack` on iOS 16+, `NavigationView` in stack style on iOS 15.
private struct TouchHLENavigationContainer<Content: View>: View {
    @ViewBuilder var content: () -> Content

    var body: some View {
        if #available(iOS 16.0, *) {
            NavigationStack(root: content)
        } else {
            NavigationView(content: content)
                // Without this iPads get the split-view presentation, which
                // this UI is not laid out for.
                .navigationViewStyle(.stack)
        }
    }
}

/// `ContentUnavailableView` on iOS 17+, a hand-rolled equivalent below it.
private struct TouchHLEEmptyState: View {
    let title: String
    let systemImage: String
    let description: String

    var body: some View {
        if #available(iOS 17.0, *) {
            ContentUnavailableView {
                Label(title, systemImage: systemImage)
            } description: {
                Text(description)
            }
        } else {
            VStack(spacing: 10) {
                Image(systemName: systemImage)
                    .font(.system(size: 48, weight: .medium))
                    .foregroundStyle(.secondary)
                Text(title)
                    .font(.title2.bold())
                Text(description)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .padding(32)
        }
    }
}

extension View {
    /// `onChange(of:)` without tripping the iOS 17 two-parameter signature,
    /// which does not exist on iOS 15 or 16.
    @ViewBuilder
    func touchHLEOnChange<Value: Equatable>(
        of value: Value,
        perform action: @escaping (Value) -> Void
    ) -> some View {
        if #available(iOS 17.0, *) {
            onChange(of: value) { _, newValue in action(newValue) }
        } else {
            onChange(of: value, perform: action)
        }
    }
}

/// Interface and device orientations are mirrored for the landscape cases.
private func touchHLEDeviceOrientation(
    for mask: UIInterfaceOrientationMask
) -> UIDeviceOrientation? {
    if mask.contains(.landscapeLeft) {
        return .landscapeRight
    }
    if mask.contains(.landscapeRight) {
        return .landscapeLeft
    }
    if mask.contains(.portrait) {
        return .portrait
    }
    return nil
}

/// Ask UIKit to rotate. On iOS 16+ that is `requestGeometryUpdate` plus
/// `setNeedsUpdateOfSupportedInterfaceOrientations`. Neither exists on iOS 15,
/// where the only lever is the device orientation UIKit follows, so set that
/// and re-ask UIKit to rotate.
@MainActor
private func touchHLEApplyOrientation(
    _ mask: UIInterfaceOrientationMask,
    viewController: UIViewController?,
    scene: UIWindowScene?
) {
    if #available(iOS 16.0, *) {
        viewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
        scene?.requestGeometryUpdate(.iOS(interfaceOrientations: mask))
    } else {
        // `UIDevice.orientation` is read-only in the public API, but UIKit
        // backs it with a settable property, and driving it is the only way to
        // start a rotation before iOS 16. `responds(to:)` keeps this a no-op
        // rather than a crash if that ever stops being true.
        let device = UIDevice.current
        if let deviceOrientation = touchHLEDeviceOrientation(for: mask),
           device.responds(to: NSSelectorFromString("setOrientation:")) {
            device.setValue(deviceOrientation.rawValue, forKey: "orientation")
        }
        UIViewController.attemptRotationToDeviceOrientation()
    }
}

/// Values stored in the "orientation" setting. These are the user's choice, not
/// the guest orientation codes the emulator takes — `launchOrientation` maps
/// between them.
private enum OrientationSetting {
    static let automatic = 0
    static let landscapeLeft = 1
    static let landscapeRight = 2
    // 3 is skipped on purpose: the emulator maps that one to --upside-down.
    static let portrait = 4
}

private struct GameFile: Identifiable {
    let url: URL
    let displayName: String
    let bundleIdentifier: String?
    let orientationCapabilities: UInt32
    let icon: UIImage?

    var id: String { url.path }

    func launchOrientation(
        override orientation: Int,
        currentInterfaceOrientation: UIInterfaceOrientation
    ) -> Int {
        let supportsPortrait = orientationCapabilities & 1 != 0
        let supportsLandscape = orientationCapabilities & 2 != 0
        // An explicit landscape or portrait choice overrides what the device is
        // doing, but never what a single-orientation bundle declares.
        let isExplicitLandscape = orientation == OrientationSetting.landscapeLeft
            || orientation == OrientationSetting.landscapeRight
        let isExplicitPortrait = orientation == OrientationSetting.portrait

        if supportsPortrait && !supportsLandscape {
            return 0
        }
        if supportsLandscape && !supportsPortrait {
            if isExplicitLandscape {
                return orientation
            }
            // Some games advertise landscape but render portrait anyway —
            // Sword of Fargoal builds a 320x480 view — so allow forcing it.
            if isExplicitPortrait {
                return 0
            }
            return currentInterfaceOrientation == .landscapeRight ? 2 : 1
        }
        if isExplicitLandscape {
            return orientation
        }
        if isExplicitPortrait {
            return 0
        }
        switch currentInterfaceOrientation {
        case .landscapeLeft:
            return 1
        case .landscapeRight:
            return 2
        default:
            return 0
        }
    }
}

/// A launch held back because JIT is not enabled, kept so it can be started
/// unchanged if the user goes ahead anyway.
private struct HeldLaunch: Identifiable {
    let game: GameFile
    let scaleHack: Int
    let orientation: Int
    let networkAccess: Bool
    let analogTilt: Bool

    var id: String { game.id }
}

@MainActor
private final class GameLibrary: ObservableObject {
    @Published var games: [GameFile] = []
    @Published var importError: String?
    @Published var launchError: String?
    @Published var heldLaunch: HeldLaunch?
    @Published var isLaunching = false
    @Published var isImporting = false

    let appsDirectory: URL

    /// Prefer this port's metadata parser, which catches malformed-bundle
    /// panics before they reach Swift, regardless of the selected gameplay core.
    private var metadataCore: EmulatorCore? {
        let preferred: CoreKind = CoreKind.hyperHLE.isAvailable ? .hyperHLE : CoreSelection.defaultKind
        if let core = try? EmulatorCore.load(preferred) {
            return core
        }
        return CoreKind.installed
            .filter { $0 != preferred }
            .lazy
            .compactMap { try? EmulatorCore.load($0) }
            .first
    }

    init() {
        let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        appsDirectory = documents.appendingPathComponent("HyperHLE_apps", isDirectory: true)
        migrateLegacyNetworkSetting(in: documents)
        reload()
    }

    func reload() {
        guard !isLaunching, !isImporting else { return }
        do {
            try FileManager.default.createDirectory(
                at: appsDirectory,
                withIntermediateDirectories: true
            )
            games = try FileManager.default.contentsOfDirectory(
                at: appsDirectory,
                includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles]
            )
            .filter { ["ipa", "app"].contains($0.pathExtension.lowercased()) }
            .map(gameFile(from:))
            .sorted {
                $0.displayName.localizedCaseInsensitiveCompare($1.displayName) == .orderedAscending
            }
        } catch {
            importError = error.localizedDescription
        }
    }

    func importGame(from sourceURL: URL) {
        guard !isLaunching, !isImporting else { return }
        isImporting = true
        let destinationURL = uniqueDestination(for: sourceURL.lastPathComponent)
        let stagingURL = appsDirectory.appendingPathComponent(".import-\(UUID().uuidString)")

        Task {
            do {
                try await Task.detached(priority: .userInitiated) {
                    let hasAccess = sourceURL.startAccessingSecurityScopedResource()
                    defer {
                        if hasAccess {
                            sourceURL.stopAccessingSecurityScopedResource()
                        }
                        try? FileManager.default.removeItem(at: stagingURL)
                    }
                    try FileManager.default.createDirectory(
                        at: stagingURL.deletingLastPathComponent(),
                        withIntermediateDirectories: true
                    )
                    var coordinationError: NSError?
                    var copyError: Error?
                    NSFileCoordinator().coordinate(
                        readingItemAt: sourceURL,
                        options: [],
                        error: &coordinationError
                    ) { coordinatedURL in
                        do {
                            try FileManager.default.copyItem(at: coordinatedURL, to: stagingURL)
                            try FileManager.default.moveItem(at: stagingURL, to: destinationURL)
                        } catch {
                            copyError = error
                        }
                    }
                    if let coordinationError { throw coordinationError }
                    if let copyError { throw copyError }
                }.value
            } catch {
                importError = error.localizedDescription
            }
            isImporting = false
            reload()
        }
    }

    func delete(_ game: GameFile) {
        guard !isLaunching, !isImporting else { return }
        do {
            try FileManager.default.removeItem(at: game.url)
            reload()
        } catch {
            importError = error.localizedDescription
        }
    }

    func launch(
        _ game: GameFile,
        scaleHack: Int,
        orientation: Int,
        networkAccess: Bool,
        analogTilt: Bool
    ) {
        guard !isLaunching, !isImporting, heldLaunch == nil else { return }
        guard touchhle_ios_jit_available() else {
            heldLaunch = HeldLaunch(
                game: game,
                scaleHack: scaleHack,
                orientation: orientation,
                networkAccess: networkAccess,
                analogTilt: analogTilt
            )
            return
        }

        start(
            game,
            scaleHack: scaleHack,
            orientation: orientation,
            networkAccess: networkAccess,
            analogTilt: analogTilt
        )
    }

    func start(_ held: HeldLaunch) {
        start(
            held.game,
            scaleHack: held.scaleHack,
            orientation: held.orientation,
            networkAccess: held.networkAccess,
            analogTilt: held.analogTilt
        )
    }

    private func start(
        _ game: GameFile,
        scaleHack: Int,
        orientation: Int,
        networkAccess: Bool,
        analogTilt: Bool
    ) {
        guard !isLaunching, !isImporting else { return }
        let core: EmulatorCore
        do {
            core = try EmulatorCore.load(
                CoreSelection.kind(forBundleIdentifier: game.bundleIdentifier)
            )
        } catch {
            launchError = error.localizedDescription
            return
        }

        isLaunching = true

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) { [weak self] in
            guard let self else { return }
            let launchOrientation = game.launchOrientation(
                override: orientation,
                currentInterfaceOrientation: TouchHLENativeHost.currentInterfaceOrientation
            )
            TouchHLENativeHost.hideHostWindow()
            TouchHLENativeHost.prepareGameControls(
                launchOrientation: launchOrientation
            ) { [weak self] in
                guard let self else { return }
                let result = EmulatorCore.withRunning(core) {
                    game.url.path.withCString { path in
                        touchhle_ios_launch_game(
                            core.runGame,
                            path,
                            Int32(scaleHack),
                            Int32(launchOrientation),
                            networkAccess ? 1 : 0,
                            analogTilt ? 1 : 0
                        )
                    }
                }

                TouchHLENativeHost.hideGameControls()
                TouchHLENativeHost.restoreHostWindow()
                self.isLaunching = false
                if result != 0 && !touchhle_ios_jit_available() {
                    // Without JIT the core stops while setting up its CPU.
                    self.launchError = "JIT isn’t enabled, so \(core.kind.displayName) couldn’t start this game. "
                        + "Enable JIT, then start the game again."
                } else if result != 0 {
                    self.launchError = "\(core.kind.displayName) could not start this game. The diagnostic log has been saved in Files."
                }
            }
        }
    }

    private func uniqueDestination(for fileName: String) -> URL {
        let original = appsDirectory.appendingPathComponent(fileName)
        guard FileManager.default.fileExists(atPath: original.path) else {
            return original
        }

        let source = URL(fileURLWithPath: fileName)
        let stem = source.deletingPathExtension().lastPathComponent
        let fileExtension = source.pathExtension
        var index = 2

        while true {
            let candidateName = fileExtension.isEmpty
                ? "\(stem) \(index)"
                : "\(stem) \(index).\(fileExtension)"
            let candidate = appsDirectory.appendingPathComponent(candidateName)
            if !FileManager.default.fileExists(atPath: candidate.path) {
                return candidate
            }
            index += 1
        }
    }

    private func gameFile(from url: URL) -> GameFile {
        let fallbackName = url.deletingPathExtension().lastPathComponent
        // Reading metadata does not run guest code.
        guard let core = metadataCore,
              let metadata = url.path.withCString({ core.metadataCreate($0) })
        else {
            return GameFile(
                url: url,
                displayName: fallbackName,
                bundleIdentifier: nil,
                orientationCapabilities: 1,
                icon: nil
            )
        }
        defer { core.metadataFree(metadata) }

        let metadataDisplayName = core.metadataDisplayName(metadata)
            .map { String(cString: $0) } ?? fallbackName
        let displayName = preferredDisplayName(
            metadataName: metadataDisplayName,
            fallbackName: fallbackName
        )
        let bundleIdentifier = core.metadataBundleIdentifier(metadata)
            .map { String(cString: $0) }
        let orientationCapabilities = core.metadataOrientationCapabilities(metadata)

        return GameFile(
            url: url,
            displayName: displayName,
            bundleIdentifier: bundleIdentifier,
            orientationCapabilities: orientationCapabilities,
            icon: gameIcon(from: metadata, core: core)
        )
    }

    private func preferredDisplayName(metadataName: String, fallbackName: String) -> String {
        let metadataIsAbbreviated = metadataName.contains("...") || metadataName.contains("…")
        let fallbackIsComplete = !fallbackName.contains("...") && !fallbackName.contains("…")
        guard metadataIsAbbreviated, fallbackIsComplete else { return metadataName }

        return fallbackName.replacingOccurrences(of: "_", with: " ")
    }

    private func gameIcon(from metadata: OpaquePointer, core: EmulatorCore) -> UIImage? {
        let width = Int(core.metadataIconWidth(metadata))
        let height = Int(core.metadataIconHeight(metadata))
        guard width > 0,
              height > 0,
              let pixels = core.metadataIconRGBA(metadata)
        else {
            return nil
        }

        let data = Data(bytes: pixels, count: width * height * 4)
        guard let provider = CGDataProvider(data: data as CFData),
              let image = CGImage(
                width: width,
                height: height,
                bitsPerComponent: 8,
                bitsPerPixel: 32,
                bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: [
                    CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                    .byteOrder32Big
                ],
                provider: provider,
                decode: nil,
                shouldInterpolate: true,
                intent: .defaultIntent
              )
        else {
            return nil
        }

        return UIImage(cgImage: image)
    }

    private func migrateLegacyNetworkSetting(in documents: URL) {
        let defaults = UserDefaults.standard
        guard defaults.object(forKey: "networkAccess") == nil else { return }

        let legacyURL = documents.appendingPathComponent(".touchHLE_network_access")
        guard let value = try? String(contentsOf: legacyURL, encoding: .utf8) else { return }
        defaults.set(value.trimmingCharacters(in: .whitespacesAndNewlines) == "enabled", forKey: "networkAccess")
    }
}

private final class GameControlsWindow: UIWindow {
    weak var interactiveView: UIView?

    // Only `hitTest` may be overridden here. Overriding `point(inside:)` on a
    // UIWindow also changes how UIKit picks which window an event belongs to,
    // which stops *every* window in the scene (including the SDL game window)
    // from receiving touches. Letting `super.hitTest` do the work and merely
    // filtering the result keeps the pass-through behaviour without that.
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        guard let hitView = super.hitTest(point, with: event),
              let interactiveView,
              hitView === interactiveView || hitView.isDescendant(of: interactiveView)
        else {
            return nil
        }
        return hitView
    }
}

private final class GameControlsViewController: UIViewController {
    var allowedOrientations: UIInterfaceOrientationMask = .portrait
    var onExit: (() -> Void)?

    private(set) lazy var exitButton: UIButton = {
        let button = UIButton(type: .system)
        var configuration = ClassicChrome.gameControl()
        let symbolConfiguration = UIImage.SymbolConfiguration(pointSize: 19, weight: .bold)
        configuration.image = UIImage(
            systemName: "rectangle.portrait.and.arrow.right",
            withConfiguration: symbolConfiguration
        )?.withRenderingMode(.alwaysTemplate)
        button.configuration = configuration
        button.tintColor = .white
        button.accessibilityLabel = "Exit Game"
        button.accessibilityHint = "Stops the game and returns to your library"
        button.addTarget(self, action: #selector(exitGame), for: .touchUpInside)
        button.translatesAutoresizingMaskIntoConstraints = false
        return button
    }()

    private lazy var fpsIndicator: UIButton = {
        let indicator = UIButton(type: .system)
        var configuration = ClassicChrome.gameControl()
        configuration.title = "— FPS"
        indicator.configuration = configuration
        indicator.isUserInteractionEnabled = false
        indicator.accessibilityLabel = "Frame rate"
        indicator.translatesAutoresizingMaskIntoConstraints = false
        return indicator
    }()

    private var fpsTimer: Timer?

    override var supportedInterfaceOrientations: UIInterfaceOrientationMask {
        allowedOrientations
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .clear
        view.addSubview(exitButton)

        NSLayoutConstraint.activate([
            exitButton.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 10),
            exitButton.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            exitButton.widthAnchor.constraint(equalToConstant: 48),
            exitButton.heightAnchor.constraint(equalToConstant: 48)
        ])

        guard UserDefaults.standard.bool(forKey: "showFPSOverlay") else { return }

        view.addSubview(fpsIndicator)
        NSLayoutConstraint.activate([
            fpsIndicator.centerYAnchor.constraint(equalTo: exitButton.centerYAnchor),
            fpsIndicator.trailingAnchor.constraint(equalTo: exitButton.leadingAnchor, constant: -8),
            fpsIndicator.heightAnchor.constraint(equalToConstant: 48)
        ])

        updateFPS()
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in
            self?.updateFPS()
        }
        fpsTimer = timer
        RunLoop.main.add(timer, forMode: .common)
    }

    deinit {
        fpsTimer?.invalidate()
    }

    @objc private func exitGame() {
        exitButton.isEnabled = false
        onExit?()
    }

    @objc private func updateFPS() {
        let fps = EmulatorCore.running?.currentFPS() ?? 0
        fpsIndicator.configuration?.title = fps > 0 ? "\(Int(fps.rounded())) FPS" : "— FPS"
        fpsIndicator.accessibilityValue = fps > 0 ? "\(Int(fps.rounded())) frames per second" : "Unavailable"
    }
}

@objc(TouchHLENativeHost)
final class TouchHLENativeHost: NSObject {
    private static let shared = TouchHLENativeHost()
    private var window: UIWindow?
    private var gameControlsWindow: GameControlsWindow?

    @MainActor
    static var currentInterfaceOrientation: UIInterfaceOrientation {
        shared.window?.windowScene?.interfaceOrientation ?? .portrait
    }

    @MainActor
    @objc class func start() {
        shared.presentLibrary()
    }

    @MainActor
    static func restoreHostWindow() {
        guard let window = shared.window else { return }
        window.makeKeyAndVisible()
        touchHLEApplyOrientation(
            .portrait,
            viewController: window.rootViewController,
            scene: window.windowScene
        )
    }

    @MainActor
    static func hideHostWindow() {
        shared.window?.isHidden = true
    }

    @MainActor
    static func prepareGameControls(
        launchOrientation: Int,
        completion: @escaping @MainActor () -> Void
    ) {
        shared.presentGameControls(
            launchOrientation: launchOrientation,
            completion: completion
        )
    }

    @MainActor
    static func hideGameControls() {
        shared.dismissGameControls()
    }

    @MainActor
    private func presentLibrary() {
        guard let windowScene = UIApplication.shared.connectedScenes
            .compactMap({ $0 as? UIWindowScene })
            .first else {
            return
        }

        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = UIHostingController(rootView: LibraryView())
        window.overrideUserInterfaceStyle = .light
        window.tintColor = UIColor(red: 56 / 255, green: 84 / 255, blue: 135 / 255, alpha: 1)
        window.makeKeyAndVisible()
        self.window = window
    }

    @MainActor
    private func presentGameControls(
        launchOrientation: Int,
        completion: @escaping @MainActor () -> Void
    ) {
        guard gameControlsWindow == nil,
              let windowScene = window?.windowScene
        else {
            completion()
            return
        }

        let controlsWindow = GameControlsWindow(windowScene: windowScene)
        controlsWindow.windowLevel = UIWindow.Level.normal + 3
        controlsWindow.accessibilityIdentifier = "HyperHLE.gameControls"
        controlsWindow.backgroundColor = .clear

        let viewController = GameControlsViewController()
        let launchOrientationMask: UIInterfaceOrientationMask
        switch launchOrientation {
        case 1:
            launchOrientationMask = .landscapeLeft
        case 2:
            launchOrientationMask = .landscapeRight
        default:
            launchOrientationMask = .portrait
        }
        viewController.allowedOrientations = launchOrientationMask
        viewController.onExit = { [weak self] in
            self?.returnToLibrary()
        }

        controlsWindow.rootViewController = viewController
        viewController.loadViewIfNeeded()
        controlsWindow.interactiveView = viewController.exitButton
        controlsWindow.isHidden = false
        gameControlsWindow = controlsWindow

        touchHLEApplyOrientation(
            launchOrientationMask,
            viewController: viewController,
            scene: windowScene
        )
        waitForGameSurface(
            windowScene: windowScene,
            orientationMask: launchOrientationMask,
            expectsLandscape: launchOrientation == 1 || launchOrientation == 2,
            remainingAttempts: 30,
            completion: completion
        )
    }

    @MainActor
    private func waitForGameSurface(
        windowScene: UIWindowScene,
        orientationMask: UIInterfaceOrientationMask,
        expectsLandscape: Bool,
        remainingAttempts: Int,
        completion: @escaping @MainActor () -> Void
    ) {
        let bounds = windowScene.coordinateSpace.bounds
        let hasExpectedShape = expectsLandscape
            ? bounds.width > bounds.height
            : bounds.height >= bounds.width
        let hasExpectedOrientation = expectsLandscape
            ? windowScene.interfaceOrientation.isLandscape
            : windowScene.interfaceOrientation.isPortrait

        if (hasExpectedShape && hasExpectedOrientation) || remainingAttempts == 0 {
            gameControlsWindow?.frame = bounds
            gameControlsWindow?.layoutIfNeeded()
            if let viewController = gameControlsWindow?.rootViewController as? GameControlsViewController {
                viewController.allowedOrientations = orientationMask
                touchHLEApplyOrientation(
                    orientationMask,
                    viewController: viewController,
                    scene: nil
                )
            }
            print(
                "HyperHLE game surface ready: orientation=\(windowScene.interfaceOrientation.rawValue) " +
                "bounds=\(Int(bounds.width))x\(Int(bounds.height))"
            )
            // `interfaceOrientation` flips as soon as the rotation is applied,
            // but UIKit's scene-geometry transaction can still be in flight.
            // The emulator takes the main thread and never gives it back, so if
            // we start it mid-transition the scene never finishes rotating and
            // UIKit stops dispatching touches to every window in it — timers
            // and hit-testing keep working, which is what made this so hard to
            // see. Give the transition run-loop turns to commit first.
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
                completion()
            }
            return
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            self?.waitForGameSurface(
                windowScene: windowScene,
                orientationMask: orientationMask,
                expectsLandscape: expectsLandscape,
                remainingAttempts: remainingAttempts - 1,
                completion: completion
            )
        }
    }

    @MainActor
    private func dismissGameControls() {
        gameControlsWindow?.isHidden = true
        gameControlsWindow?.rootViewController = nil
        gameControlsWindow = nil
    }

    @MainActor
    @objc private func returnToLibrary() {
        EmulatorCore.running?.requestExit()
    }
}

private struct LibraryView: View {
    @StateObject private var library = GameLibrary()
    @AppStorage("showLockScreen") private var showLockScreen = true
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var didUnlock = false
    @State private var editing = false
    @State private var pendingDelete: GameFile?
    @State private var showingImporter = false
    @State private var showingSettings = false
    @State private var showingAbout = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL

    @AppStorage("scaleHack") private var scaleHack = 3
    @AppStorage("orientation") private var orientation = 0
    @AppStorage("networkAccess") private var networkAccess = false
    @AppStorage("analogTilt") private var analogTilt = true

    private static let ipaType = UTType(filenameExtension: "ipa") ?? .archive

    var body: some View {
        ZStack {
            if didUnlock || !showLockScreen {
                home
                    .transition(.opacity)
            } else {
                ClassicLockScreen {
                    withAnimation(reduceMotion ? nil : .easeOut(duration: 0.32)) { didUnlock = true }
                }
                .transition(.move(edge: .top))
            }
        }
    }

    private var home: some View {
        TouchHLENavigationContainer {
            ClassicPage(title: "Library", leading: {
                Button(editing ? "Done" : "Edit") { editing.toggle() }
                    .disabled(library.games.isEmpty)
            }, trailing: {
                Button("Settings") { showingSettings = true }
            }) {
                VStack(spacing: 0) {
                    ScrollView {
                        if library.games.isEmpty {
                            Text("Import a 32-bit iPhone game to add it to your library.")
                                .font(.custom("HelveticaNeue", size: 17, relativeTo: .body))
                                .multilineTextAlignment(.center).padding(24)
                        } else {
                            LazyVGrid(columns: [GridItem(.adaptive(minimum: 64, maximum: 90), spacing: 8)],
                                      alignment: .leading, spacing: 16) {
                                ForEach(Array(library.games.enumerated()), id: \.element.id) { index, game in
                                    GameRow(game: game, index: index, editing: editing,
                                            edit: { editing = true }, launch: {
                                        library.launch(game, scaleHack: scaleHack, orientation: orientation,
                                                       networkAccess: networkAccess, analogTilt: analogTilt)
                                    }, delete: { pendingDelete = game })
                                }
                            }
                            .padding(.horizontal, 12).padding(.vertical, 16)
                        }
                    }
                    .background(ClassicWallpaper())
                    .foregroundStyle(.white)
                    .refreshable { library.reload() }
                    HStack {
                        Button("About") { showingAbout = true }
                        Spacer()
                        Button { showingImporter = true } label: {
                            Label("Import Game", systemImage: "plus")
                        }
                        .buttonStyle(ClassicBarButton(prominent: true))
                        Spacer()
                        EnableJITButton()
                    }
                    .buttonStyle(ClassicBarButton())
                    .padding(.horizontal, 5)
                    .frame(height: 44)
                    .background(ClassicChrome.navigation.ignoresSafeArea(edges: .bottom))
                }
            }
            .disabled(pendingDelete != nil)
            .accessibilityHidden(pendingDelete != nil)
            .overlay {
                if let game = pendingDelete {
                    ClassicDeleteAlert(name: game.displayName, cancel: { pendingDelete = nil }) {
                        pendingDelete = nil
                        library.delete(game)
                        if library.games.isEmpty { editing = false }
                    }
                    .transition(.scale(scale: 0.86).combined(with: .opacity))
                }
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: pendingDelete?.id)
            .fileImporter(
                isPresented: $showingImporter,
                allowedContentTypes: [Self.ipaType],
                allowsMultipleSelection: false
            ) { result in
                switch result {
                case .success(let urls):
                    if let url = urls.first {
                        library.importGame(from: url)
                    }
                case .failure(let error):
                    library.importError = error.localizedDescription
                }
            }
            .fullScreenCover(isPresented: $showingSettings) {
                SettingsView()
            }
            .fullScreenCover(isPresented: $showingAbout) {
                AboutView()
            }
            .alert("Couldn’t Import Game", isPresented: errorBinding(for: $library.importError)) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(library.importError ?? "Unknown error")
            }
            .alert("Game Couldn’t Start", isPresented: errorBinding(for: $library.launchError)) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(library.launchError ?? "Unknown error")
            }
            .alert(
                "JIT Isn’t Enabled",
                isPresented: heldLaunchBinding,
                presenting: library.heldLaunch
            ) { held in
                Button("Enable JIT") {
                    if let url = StikDebug.enableJITURL {
                        openURL(url)
                    }
                }
                Button("Start Anyway", role: .destructive) {
                    library.start(held)
                }
                Button("Cancel", role: .cancel) {}
            } message: { _ in
                Text(JITMethod.current.unavailableMessage)
            }
            .disabled(library.isLaunching || library.isImporting)
            .overlay {
                if library.isLaunching || library.isImporting {
                    VStack(spacing: 12) {
                        ProgressView()
                        Text(library.isImporting ? "Importing game…" : "Starting game…")
                            .font(.headline)
                    }
                    .padding(24)
                    .touchHLELaunchOverlayStyle()
                }
            }
        }
        .touchHLEOnChange(of: scenePhase) { newPhase in
            if newPhase == .active {
                library.reload()
            }
        }
    }

    private var heldLaunchBinding: Binding<Bool> {
        Binding(
            get: { library.heldLaunch != nil },
            set: { isPresented in
                if !isPresented {
                    library.heldLaunch = nil
                }
            }
        )
    }

    private func errorBinding(for error: Binding<String?>) -> Binding<Bool> {
        Binding(
            get: { error.wrappedValue != nil },
            set: { isPresented in
                if !isPresented {
                    error.wrappedValue = nil
                }
            }
        )
    }
}

private enum StikDebug {
    /// Asks StikDebug to attach to this app and enable JIT.
    static var enableJITURL: URL? {
        guard let bundleIdentifier = Bundle.main.bundleIdentifier else { return nil }

        var components = URLComponents()
        components.scheme = "stikdebug"
        components.host = "enable-jit"
        components.queryItems = [
            URLQueryItem(name: "bundle-id", value: bundleIdentifier),
            URLQueryItem(name: "script-name", value: "universal.js")
        ]
        return components.url
    }
}

/// How this install can get JIT, which decides what the UI should offer.
private enum JITMethod {
    /// TrollStore granted `dynamic-codesigning`: JIT is on and stays on.
    case permanent
    /// StikDebug can attach on demand, from inside the app (iOS 17.4+).
    case stikDebug
    /// A debugger has to be attached from outside before the game starts —
    /// TrollStore's "Enable JIT" below iOS 17.4, or AltJIT. There is nothing
    /// useful for the app to offer here beyond saying so.
    case external

    static var current: JITMethod {
        if touchhle_ios_jit_available() && !touchhle_ios_jit_is_from_debugger() {
            return .permanent
        }
        if #available(iOS 17.4, *) {
            return .stikDebug
        }
        return .external
    }

    /// Shown when a launch is held back because JIT is off.
    var unavailableMessage: String {
        switch self {
        case .permanent, .stikDebug:
            return "Games need JIT, and without it HyperHLE closes the moment one starts. "
                + "Enable JIT in StikDebug, then start the game again."
        case .external:
            return "Games need JIT, and without it HyperHLE closes the moment one starts. "
                + "Enable JIT for HyperHLE in TrollStore, or with AltJIT, then start the "
                + "game again."
        }
    }

    /// Explains what has to happen, and how often.
    var footer: String {
        switch self {
        case .permanent:
            return "This install has permanent JIT, so there is nothing to enable."
        case .stikDebug:
            return "JIT must be enabled again whenever HyperHLE starts as a new app process."
        case .external:
            return "StikDebug needs iOS 17.4 or newer. Enable JIT for HyperHLE in TrollStore, "
                + "or with AltJIT, each time it starts as a new app process."
        }
    }
}

private struct EnableJITButton: View {
    @Environment(\.openURL) private var openURL
    @State private var showingUnavailableAlert = false

    var body: some View {
        // Hidden when it cannot help: StikDebug is iOS 17.4+, and a TrollStore
        // build with permanent JIT never needs it.
        if JITMethod.current == .stikDebug {
            button
        }
    }

    private var button: some View {
        Button {
            guard let url = StikDebug.enableJITURL else {
                showingUnavailableAlert = true
                return
            }

            openURL(url) { accepted in
                if !accepted {
                    showingUnavailableAlert = true
                }
            }
        } label: {
            Label("Enable JIT", systemImage: "bolt.fill")
        }
        .accessibilityHint("Opens StikDebug and enables JIT for HyperHLE")
        .alert("StikDebug Not Available", isPresented: $showingUnavailableAlert) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("Install and configure StikDebug, then try again. LocalDevVPN must be connected.")
        }
    }
}

private extension View {
    func touchHLELaunchOverlayStyle() -> some View {
        foregroundStyle(.white)
            .background(Color(white: 0.10).opacity(0.84), in: RoundedRectangle(cornerRadius: 12))
    }
}

private struct GameRow: View {
    let game: GameFile
    let index: Int
    let editing: Bool
    let edit: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let launch: () -> Void
    let delete: () -> Void

    /// `nil` means this game follows the default core.
    @State private var coreOverride: CoreKind?
    @AppStorage("defaultCore") private var defaultCoreRaw = ""

    private var defaultCore: CoreKind {
        CoreSelection.kind(forStoredDefault: defaultCoreRaw)
    }

    private var core: CoreKind {
        coreOverride ?? defaultCore
    }

    private var coreSelection: Binding<CoreKind?> {
        Binding(
            get: { coreOverride },
            set: { newValue in
                coreOverride = newValue
                CoreSelection.setOverride(newValue, forBundleIdentifier: game.bundleIdentifier)
            }
        )
    }

    var body: some View {
        VStack(spacing: 3) {
            TimelineView(.animation(minimumInterval: 1.0 / 24, paused: !editing || reduceMotion)) { tick in
                let phase = tick.date.timeIntervalSinceReferenceDate * (2 * Double.pi / 0.30) + Double(index) * 1.7
                ZStack(alignment: .topLeading) {
                    VStack(spacing: 3) {
                        Group {
                            if let icon = game.icon {
                                Image(uiImage: icon).resizable().scaledToFill()
                            } else {
                                ZStack {
                                    ClassicChrome.navigation
                                    Image(systemName: "gamecontroller.fill").foregroundStyle(.white)
                                }
                            }
                        }
                        .frame(width: 57, height: 57)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .circular))
                        .shadow(color: .black.opacity(0.45), radius: 1, y: 2)
                        Text(game.displayName)
                            .font(.custom("HelveticaNeue-Bold", size: 12))
                            .lineLimit(1)
                            .shadow(color: .black, radius: 1, y: 1)
                    }
                    .frame(maxWidth: .infinity)
                    .contentShape(Rectangle())
                    .gesture(LongPressGesture(minimumDuration: 0.5).exclusively(before: TapGesture())
                        .onEnded { result in
                            switch result {
                            case .first: edit()
                            case .second: if !editing { launch() }
                            }
                        })
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(game.displayName).accessibilityAddTraits(.isButton)
                    .accessibilityAction { if !editing { launch() } }
                    .accessibilityAction(named: Text("Edit games")) { edit() }
                    if editing {
                        Button(action: delete) { ClassicRemoveBadge().frame(width: 44, height: 44) }
                            .buttonStyle(.plain)
                            .offset(x: -12, y: -19)
                            .accessibilityLabel("Delete \(game.displayName)")
                    }
                }
                .rotationEffect(.degrees(editing && !reduceMotion ? sin(phase) * 2 : 0))
            }
            if CoreKind.installed.count > 1, game.bundleIdentifier != nil {
                Menu {
                    Picker("Core", selection: coreSelection) {
                        Text("Default (\(defaultCore.displayName))").tag(CoreKind?.none)
                        ForEach(CoreKind.installed) { kind in Text(kind.displayName).tag(CoreKind?.some(kind)) }
                    }
                } label: {
                    Text(core.displayName).font(.custom("HelveticaNeue", size: 12))
                }
                .accessibilityLabel("Core for \(game.displayName)")
            }
        }
        .onAppear {
            coreOverride = CoreSelection.override(forBundleIdentifier: game.bundleIdentifier)
        }
    }
}

private struct SettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @AppStorage("scaleHack") private var scaleHack = 3
    @AppStorage("orientation") private var orientation = 0
    @AppStorage("networkAccess") private var networkAccess = false
    @AppStorage("analogTilt") private var analogTilt = true
    @AppStorage("defaultCore") private var defaultCoreRaw = ""
    @AppStorage("showLockScreen") private var showLockScreen = true

    private var defaultCore: CoreKind {
        CoreSelection.kind(forStoredDefault: defaultCoreRaw)
    }

    var body: some View {
        TouchHLENavigationContainer {
            ClassicPage(title: "Settings", leading: { EmptyView() }, trailing: {
                Button("Done") { dismiss() }.buttonStyle(ClassicBarButton(prominent: true))
            }) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 18) {
                        if CoreKind.installed.count > 1 {
                            ClassicGroup(title: "Emulator Core", footer: "Games use this core unless you pick a different one for them. Use the core selector below a game in your library to do that.") {
                                ForEach(CoreKind.installed) { kind in
                                    if kind != CoreKind.installed.first { Divider() }
                                    CoreChoiceRow(kind: kind, isSelected: kind == defaultCore) {
                                        defaultCoreRaw = kind.rawValue
                                    }.classicRow()
                                }
                            }
                        }
                        ClassicGroup(title: "Display") {
                            ClassicChoiceRow(title: "Resolution Scale", selection: $scaleHack,
                                choices: [("Off", 1), ("2×", 2), ("3×", 3), ("4×", 4)])
                            Divider()
                            ClassicChoiceRow(title: "Starting Orientation", selection: $orientation,
                                choices: [("Automatic", OrientationSetting.automatic),
                                          ("Portrait", OrientationSetting.portrait),
                                          ("Landscape Left", OrientationSetting.landscapeLeft),
                                          ("Landscape Right", OrientationSetting.landscapeRight)])
                        }
                        ClassicGroup(title: "Permissions", footer: "Some games need network access. Leave this off unless a game requires it.") {
                            Toggle("Network Access", isOn: $networkAccess)
                        }
                        ClassicGroup(title: "Controls") {
                            Toggle("Analog Sticks Control Tilt", isOn: $analogTilt)
                            Divider()
                            Toggle("Show Slide to Unlock", isOn: $showLockScreen)
                        }
                        ClassicGroup(title: "JIT", footer: JITMethod.current.footer) {
                            if JITMethod.current == .stikDebug { EnableJITButton().classicRow() }
                        }
                        ClassicGroup(title: "Advanced", footer: "Settings apply the next time you start a game.") {
                            NavigationLink {
                                DeveloperToolsView()
                            } label: {
                                HStack {
                                    Text("Developer Tools")
                                    Spacer()
                                    Image(systemName: "chevron.right").font(.caption.bold()).foregroundStyle(.gray)
                                }.classicRow()
                            }.buttonStyle(.plain)
                        }
                    }
                    .toggleStyle(ClassicToggle())
                    .padding(.horizontal, 10)
                    .padding(.vertical, 13)
                }
            }
        }
    }
}

/// One core in the settings list: name, version, what it is for, and a
/// checkmark. A list of these reads more clearly than a picker, and it leaves
/// room to say what each core actually does.
private struct CoreChoiceRow: View {
    let kind: CoreKind
    let isSelected: Bool
    let select: () -> Void

    var body: some View {
        Button(action: select) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 7) {
                        Text(kind.displayName)
                            .font(.body.weight(isSelected ? .semibold : .regular))
                            .foregroundStyle(.primary)
                        Text(kind.version)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(.quaternary, in: Capsule())
                    }
                    Text(kind.summary)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                Spacer(minLength: 0)

                Image(systemName: "checkmark")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                    .opacity(isSelected ? 1 : 0)
                    .accessibilityHidden(true)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
    }
}

private struct DeveloperToolsView: View {
    @AppStorage("showFPSOverlay") private var showFPSOverlay = false

    var body: some View {
        ClassicPage(title: "Developer Tools", leading: { ClassicBack(title: "Settings") }, trailing: { EmptyView() }) {
            ScrollView {
                ClassicGroup(title: "Performance", footer: "Displays a small frame-rate counter beside the exit button. This is intended for testing and is off by default.") {
                    Toggle("Show FPS During Games", isOn: $showFPSOverlay)
                        .toggleStyle(ClassicToggle())
                }.padding(10)
            }
        }
    }
}

private struct AboutView: View {
    @Environment(\.dismiss) private var dismiss

    private var versionDescription: String {
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "Unknown"
        let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "Unknown"
        return "Version \(version) (\(build))"
    }

    /// The asset catalog copy, not the app icon. `CFBundleIconFiles` only
    /// reaches `AppIcon60x60`, whose largest bundled representation is 120x120,
    /// and this is drawn at 88pt — 264 pixels on a 3x screen, so the icon
    /// arrived visibly upscaled. Falls back to the old lookup if the asset is
    /// ever missing.
    private var appIcon: UIImage? {
        if let icon = UIImage(named: "AboutIcon") {
            return icon
        }

        guard
            let icons = Bundle.main.infoDictionary?["CFBundleIcons"] as? [String: Any],
            let primaryIcon = icons["CFBundlePrimaryIcon"] as? [String: Any],
            let iconFiles = primaryIcon["CFBundleIconFiles"] as? [String],
            let iconName = iconFiles.last
        else {
            return nil
        }

        return UIImage(named: iconName)
    }

    var body: some View {
        TouchHLENavigationContainer {
            ClassicPage(title: "About", leading: { EmptyView() }, trailing: {
                Button("Done") { dismiss() }.buttonStyle(ClassicBarButton(prominent: true))
            }) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 18) {
                ClassicGroup {
                    VStack(spacing: 14) {
                        Group {
                            if let appIcon {
                                Image(uiImage: appIcon)
                                    .resizable()
                                    .scaledToFill()
                            } else {
                                Image(systemName: "iphone.gen3")
                                    .font(.system(size: 42, weight: .medium))
                                    .foregroundStyle(.blue)
                            }
                        }
                        .frame(width: 88, height: 88)
                        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))

                        VStack(spacing: 4) {
                            Text("HyperHLE")
                                .font(.title2.bold())
                            Text("High-level emulator for early iPhone OS apps")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                            Text(versionDescription)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }

                        Text(
                            CoreKind.installed
                                .map { "\($0.displayName) \($0.version)" }
                                .joined(separator: " • ")
                        )
                        .font(.footnote)
                        .foregroundStyle(.tertiary)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 18)
                }

                ClassicGroup(title: "About") {
                    Text("HyperHLE plays older 32-bit iPhone games on modern devices, without including any Apple software. It is an experimental community project, and no games are included.")
                        .font(.custom("HelveticaNeue", size: 16, relativeTo: .body)).padding(10)

                    Link(destination: URL(string: "https://github.com/KlugKlugTG/HyperHLE-Reborn")!) {
                        Label("HyperHLE-Reborn on GitHub", systemImage: "chevron.left.forwardslash.chevron.right").classicRow()
                    }
                }

                ClassicGroup(title: "Credits", footer: "Licensed under MPL-2.0, subject to the existing third-party licence requirements.") {
                    Text("HyperHLE is a fork of touchHLE. This iOS app, its build system and its packaging come from Applesauce, an unaffiliated iOS port of touchHLE and HyperHLE.")
                        .font(.custom("HelveticaNeue", size: 16, relativeTo: .body)).padding(10)

                    Text("None of those projects is connected to this build or endorses it, so please report problems here rather than to them.")
                        .font(.custom("HelveticaNeue", size: 16, relativeTo: .body)).padding(10)

                    Link(destination: URL(string: "https://github.com/johnny901901901/Applesauce")!) {
                        Label("Applesauce", systemImage: "chevron.left.forwardslash.chevron.right").classicRow()
                    }

                    Link(destination: URL(string: "https://touchhle.org/")!) {
                        Label("touchHLE Website", systemImage: "safari").classicRow()
                    }

                    Link(destination: URL(string: "https://github.com/touchHLE/touchHLE")!) {
                        Label("touchHLE Upstream", systemImage: "chevron.left.forwardslash.chevron.right").classicRow()
                    }

                    Link(destination: URL(string: "https://github.com/HyperHLE/HyperHLE")!) {
                        Label("HyperHLE Core", systemImage: "chevron.left.forwardslash.chevron.right").classicRow()
                    }

                    Link(destination: URL(string: "https://appdb.touchhle.org/")!) {
                        Label("Game Compatibility", systemImage: "checkmark.seal").classicRow()
                    }
                }
                    }
                    .padding(10)
                }
            }
        }
    }
}
