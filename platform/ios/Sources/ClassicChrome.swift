import SwiftUI

// Colors sampled at one point per pixel from the 2013 UIKit Controls screen.
// Keep the system status area and the device's safe-area insets on newer phones.
enum ClassicChrome {
    static func color(_ r: Int, _ g: Int, _ b: Int) -> Color {
        Color(.sRGB, red: Double(r) / 255, green: Double(g) / 255,
              blue: Double(b) / 255, opacity: 1)
    }

    static let cell = color(247, 247, 247)
    static let header = color(76, 86, 108)
    static let value = color(56, 84, 135)
    static let rule = color(171, 175, 183)
    static let navigation = LinearGradient(stops: [
        .init(color: color(213, 221, 232), location: 0),
        .init(color: color(191, 205, 222), location: 0.025),
        .init(color: color(172, 188, 208), location: 0.23),
        .init(color: color(138, 158, 185), location: 0.50),
        .init(color: color(110, 133, 166), location: 0.74),
        .init(color: color(88, 114, 151), location: 0.97),
        .init(color: color(69, 97, 131), location: 1)
    ], startPoint: .top, endPoint: .bottom)
    static let button = LinearGradient(stops: [
        .init(color: color(163, 181, 204), location: 0),
        .init(color: color(112, 139, 174), location: 0.48),
        .init(color: color(92, 120, 159), location: 0.50),
        .init(color: color(65, 93, 133), location: 1)
    ], startPoint: .top, endPoint: .bottom)
    static let selected = LinearGradient(colors: [color(106, 159, 223), color(38, 99, 186)],
                                         startPoint: .top, endPoint: .bottom)
    static func gameControl() -> UIButton.Configuration {
        let size = CGSize(width: 20, height: 32)
        let plate = UIGraphicsImageRenderer(size: size).image { image in
            let bounds = CGRect(origin: .zero, size: size).insetBy(dx: 0.5, dy: 0.5)
            let path = UIBezierPath(roundedRect: bounds, cornerRadius: 4.5)
            path.addClip()
            let gradient = CAGradientLayer()
            gradient.frame = CGRect(origin: .zero, size: size)
            gradient.colors = [color(163, 181, 204), color(112, 139, 174),
                               color(92, 120, 159), color(65, 93, 133)].map { UIColor($0).cgColor }
            gradient.locations = [0, 0.48, 0.50, 1]
            gradient.render(in: image.cgContext)
            UIColor.black.withAlphaComponent(0.4).setStroke()
            path.stroke()
        }
        var configuration = UIButton.Configuration.plain()
        configuration.background.image = plate.resizableImage(withCapInsets:
            UIEdgeInsets(top: 0, left: 6, bottom: 0, right: 6), resizingMode: .stretch)
        configuration.background.backgroundInsets = NSDirectionalEdgeInsets(top: 6, leading: 0, bottom: 6, trailing: 0)
        configuration.baseForegroundColor = .white
        return configuration
    }

    static let rowFont = Font.custom("HelveticaNeue-Bold", size: 17, relativeTo: .body)
}

struct ClassicStripes: View {
    var body: some View {
        Canvas { ctx, size in
            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(ClassicChrome.color(214, 219, 228)))
            // The original margin repeats every eight points. At the same
            // phase it darkens by ten levels between rows 85 and 425.
            for x in stride(from: CGFloat.zero, to: size.width, by: 8) {
                for (offset, width, shade) in [(0, 1, 4), (6, 1, 2), (7, 1, 4)] {
                    ctx.fill(Path(CGRect(x: x + CGFloat(offset), y: 0, width: CGFloat(width), height: size.height)),
                             with: .color(ClassicChrome.color(214 - shade, 219 - shade, 228 - shade)))
                }
            }
            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .linearGradient(
                Gradient(colors: [.clear, .black.opacity(min(0.08, Double(size.height) / 7400))]),
                startPoint: CGPoint(x: 0, y: 70), endPoint: CGPoint(x: 0, y: size.height + 70)))
        }
        .accessibilityHidden(true)
    }
}

struct ClassicBarButton: ButtonStyle {
    var prominent = false
    var back = false
    var alert = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.custom("HelveticaNeue-Bold", size: alert ? 18 : 12))
            .foregroundStyle(.white)
            .shadow(color: .black.opacity(0.55), radius: 0, y: -1)
            .padding(.leading, back ? 15 : 9)
            .padding(.trailing, 9)
            .frame(minWidth: 30, minHeight: alert ? 42 : 29)
            .background(prominent || configuration.isPressed ? ClassicChrome.selected : ClassicChrome.button)
            .clipShape(ClassicButtonShape(back: back))
            .overlay(ClassicButtonShape(back: back).stroke(.black.opacity(0.4), lineWidth: 1))
            .shadow(color: .white.opacity(0.5), radius: 0, y: 1)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
    }
}

// Three20's toolbarBackButton uses a 4.5pt corner and a left-arrow silhouette.
private struct ClassicButtonShape: Shape {
    let back: Bool

    func path(in r: CGRect) -> Path {
        let radius: CGFloat = 4.5
        guard back else { return Path(roundedRect: r, cornerRadius: radius) }
        let neck = r.minX + 10
        var p = Path()
        p.move(to: CGPoint(x: r.minX, y: r.midY))
        p.addLine(to: CGPoint(x: neck - 2, y: r.minY + 2))
        p.addQuadCurve(to: CGPoint(x: neck + 2, y: r.minY), control: CGPoint(x: neck, y: r.minY))
        p.addArc(tangent1End: CGPoint(x: r.maxX, y: r.minY),
                 tangent2End: CGPoint(x: r.maxX, y: r.midY), radius: radius)
        p.addArc(tangent1End: CGPoint(x: r.maxX, y: r.maxY),
                 tangent2End: CGPoint(x: neck, y: r.maxY), radius: radius)
        p.addLine(to: CGPoint(x: neck + 2, y: r.maxY))
        p.addQuadCurve(to: CGPoint(x: neck - 2, y: r.maxY - 2), control: CGPoint(x: neck, y: r.maxY))
        p.closeSubpath()
        return p
    }
}

struct ClassicPage<Leading: View, Trailing: View, Content: View>: View {
    let title: String
    @ViewBuilder var leading: () -> Leading
    @ViewBuilder var trailing: () -> Trailing
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(spacing: 0) {
            ZStack {
                Text(title)
                    .font(.custom("HelveticaNeue-Bold", size: 20))
                    .foregroundStyle(.white)
                    .shadow(color: .black.opacity(0.55), radius: 0, y: -1)
                    .accessibilityAddTraits(.isHeader)
                HStack(spacing: 4) {
                    leading()
                    Spacer()
                    trailing()
                }
                .buttonStyle(ClassicBarButton())
                .padding(.horizontal, 5)
            }
            .frame(height: 44)
            .background(ClassicChrome.navigation)
            .background(ClassicChrome.color(69, 97, 131).ignoresSafeArea(edges: .top))
            content()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(ClassicStripes().ignoresSafeArea())
        .environment(\.colorScheme, .light)
        .tint(ClassicChrome.value)
        .navigationBarHidden(true)
    }
}

struct ClassicGroup<Content: View>: View {
    var title: String = ""
    var footer: String = ""
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if !title.isEmpty {
                Text(title)
                    .font(ClassicChrome.rowFont)
                    .foregroundStyle(ClassicChrome.header)
                    .shadow(color: .white, radius: 0, y: 1)
                    .padding(.horizontal, 10)
                    .accessibilityAddTraits(.isHeader)
            }
            VStack(alignment: .leading, spacing: 0, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(ClassicChrome.cell)
                .clipShape(RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(ClassicChrome.rule, lineWidth: 1))
            if !footer.isEmpty {
                Text(footer)
                    .font(.custom("HelveticaNeue", size: 14, relativeTo: .footnote))
                    .foregroundStyle(ClassicChrome.header)
                    .shadow(color: .white, radius: 0, y: 1)
                    .padding(.horizontal, 10)
            }
        }
    }
}

extension View {
    func classicRow() -> some View {
        font(ClassicChrome.rowFont)
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
    }
}

struct ClassicToggle: ToggleStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        HStack {
            Button { configuration.isOn.toggle() } label: {
                configuration.label.frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            SwitchThumb(isOn: Binding(get: { configuration.isOn }, set: { configuration.isOn = $0 }))
                .opacity(enabled ? 1 : 0.5)
        }
        .classicRow()
        .accessibilityRepresentation {
            Toggle(isOn: Binding(get: { configuration.isOn }, set: { configuration.isOn = $0 })) {
                configuration.label
            }.toggleStyle(.switch)
        }
    }

    // The track and its lettering travel under a stationary capsule mask.
    // The colors at 2, 4 and 12 points come from the 2013 UIKit capture.
    private struct SwitchThumb: View {
        @Binding var isOn: Bool
        @State private var delta: CGFloat?
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        private let travel: CGFloat = 52

        var body: some View {
            let offset = min(travel, max(0, (isOn ? travel : 0) + (delta ?? 0)))
            ZStack(alignment: .leading) {
                Capsule().fill(LinearGradient(colors: [Color(white: 0.63), Color(white: 0.96),
                                                       Color(white: 0.96)], startPoint: .top, endPoint: .center))
                Text("OFF").frame(width: 52).foregroundStyle(Color(white: 0.52))
                    .shadow(color: .white, radius: 0, y: 1).offset(x: 27 + offset)
                Capsule().fill(LinearGradient(stops: [
                    .init(color: ClassicChrome.color(36, 98, 151), location: 0),
                    .init(color: ClassicChrome.color(1, 114, 209), location: 0.08),
                    .init(color: ClassicChrome.color(0, 127, 234), location: 0.16),
                    .init(color: ClassicChrome.color(0, 127, 234), location: 0.47),
                    .init(color: ClassicChrome.color(38, 146, 237), location: 0.55),
                    .init(color: ClassicChrome.color(109, 181, 244), location: 1)
                ], startPoint: .top, endPoint: .bottom)).offset(x: offset - travel)
                Text("ON").frame(width: 52).foregroundStyle(.white)
                    .shadow(color: .black.opacity(0.5), radius: 0, y: -1)
                    .offset(x: offset - travel)
                Circle()
                    .fill(LinearGradient(colors: [Color(white: 0.82), Color(white: 0.996)],
                                         startPoint: .top, endPoint: .bottom))
                    .overlay(Circle().strokeBorder(Color(white: 0.62), lineWidth: 1.5))
                    .overlay(Circle().inset(by: 1.5).stroke(.white.opacity(0.82), lineWidth: 1))
                    .frame(width: 27, height: 27)
                    .shadow(color: .black.opacity(0.45), radius: 1)
                    .offset(x: offset)
            }
            .environment(\.font, .custom("HelveticaNeue-Bold", size: 16))
            .frame(width: 79, height: 27)
            .clipShape(Capsule())
            .overlay(Capsule().strokeBorder(.black.opacity(0.22), lineWidth: 0.5))
            .frame(height: 36)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0)
                .onChanged { delta = $0.translation.width }
                .onEnded { value in
                    let dx = value.translation.width
                    let target = abs(dx) < 4 ? !isOn : (isOn ? travel : 0) + dx >= travel / 2
                    withAnimation(reduceMotion ? nil : .easeInOut(duration: 0.22)) {
                        delta = nil
                        isOn = target
                    }
                })
        }
    }
}

struct ClassicBack: View {
    @Environment(\.dismiss) private var dismiss
    let title: String

    var body: some View {
        Button(title) { dismiss() }.buttonStyle(ClassicBarButton(back: true))
    }
}

struct ClassicChoices: View {
    let title: String
    @Binding var selection: Int
    let choices: [(String, Int)]
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ClassicPage(title: title, leading: { ClassicBack(title: "Settings") }, trailing: { EmptyView() }) {
            ScrollView {
                ClassicGroup {
                    ForEach(choices.indices, id: \.self) { index in
                        let choice = choices[index]
                        if index > 0 { Divider() }
                        Button {
                            selection = choice.1
                            dismiss()
                        } label: {
                            HStack {
                                Text(choice.0)
                                Spacer()
                                if selection == choice.1 { Image(systemName: "checkmark").foregroundStyle(ClassicChrome.value) }
                            }.classicRow()
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(selection == choice.1 ? [.isSelected] : [])
                    }
                }
                .padding(10)
            }
        }
    }
}

struct ClassicChoiceRow: View {
    let title: String
    @Binding var selection: Int
    let choices: [(String, Int)]

    var body: some View {
        NavigationLink {
            ClassicChoices(title: title, selection: $selection, choices: choices)
        } label: {
            HStack {
                Text(title)
                Spacer(minLength: 5)
                Text(choices.first { $0.1 == selection }?.0 ?? "")
                    .font(.custom("HelveticaNeue", size: 17, relativeTo: .body))
                    .foregroundStyle(ClassicChrome.value)
                Image(systemName: "chevron.right").font(.caption.bold()).foregroundStyle(.gray)
            }.classicRow()
        }.buttonStyle(.plain)
    }
}

struct ClassicWallpaper: View {
    var body: some View {
        GeometryReader { bounds in
            Image("HyperHLE_default_wallpaper").resizable().scaledToFill()
                .frame(width: bounds.size.width, height: bounds.size.height)
                .clipped()
        }
        .accessibilityHidden(true)
    }
}

struct ClassicLockScreen: View {
    let unlock: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var drag: CGFloat = 0

    private let glass = LinearGradient(stops: [
        .init(color: .white.opacity(0.34), location: 0),
        .init(color: .black.opacity(0.42), location: 0.50),
        .init(color: .black.opacity(0.64), location: 0.51),
        .init(color: .black.opacity(0.52), location: 1)
    ], startPoint: .top, endPoint: .bottom)

    var body: some View {
        GeometryReader { _ in
            ZStack {
                Color.black.ignoresSafeArea()
                ClassicWallpaper().ignoresSafeArea()
                VStack(spacing: 0) {
                    TimelineView(.periodic(from: .now, by: 1)) { clock in
                        VStack(spacing: 0) {
                            Text(clock.date, format: .dateTime.hour().minute())
                                .font(.custom("HelveticaNeue-Light", size: 66))
                            Text(clock.date, format: .dateTime.weekday(.wide).month(.wide).day())
                                .font(.custom("HelveticaNeue", size: 17))
                        }
                        .shadow(color: .black.opacity(0.75), radius: 1, y: -1)
                    }
                    .frame(maxWidth: .infinity).frame(height: 98)
                    .background(glass).overlay(alignment: .bottom) { Color.white.opacity(0.35).frame(height: 1) }
                    Spacer()
                    GeometryReader { shelf in
                        let thumb: CGFloat = 66
                        let travel = max(1, shelf.size.width - thumb - 4)
                        let x = min(travel, max(0, drag))
                        ZStack(alignment: .leading) {
                            RoundedRectangle(cornerRadius: 12)
                                .fill(LinearGradient(colors: [.black, Color(white: 0.18)],
                                                     startPoint: .top, endPoint: .bottom))
                                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.55)))
                            TimelineView(.animation(minimumInterval: 1.0 / 24, paused: reduceMotion)) { tick in
                                let time = tick.date.timeIntervalSinceReferenceDate
                                let sweep = reduceMotion ? 0.5 : (time.truncatingRemainder(dividingBy: 2.4) / 2.4) * 1.8 - 0.4
                                Text("slide to unlock")
                                    .font(.custom("HelveticaNeue", size: 23))
                                    .foregroundStyle(LinearGradient(colors: [Color(white: 0.57), .white, Color(white: 0.57)],
                                        startPoint: UnitPoint(x: CGFloat(sweep - 0.22), y: 0.5), endPoint: UnitPoint(x: CGFloat(sweep + 0.22), y: 0.5)))
                            }
                                .frame(maxWidth: .infinity).padding(.leading, thumb)
                                .opacity(max(0.0, 1.0 - Double(x / travel) / 0.55))
                            RoundedRectangle(cornerRadius: 10)
                                .fill(LinearGradient(stops: [
                                    .init(color: .white, location: 0), .init(color: Color(white: 0.85), location: 0.49),
                                    .init(color: Color(white: 0.72), location: 0.50), .init(color: Color(white: 0.91), location: 1)
                                ], startPoint: .top, endPoint: .bottom))
                                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.white.opacity(0.85)))
                                .overlay(Image(systemName: "arrow.right").font(.system(size: 28, weight: .heavy))
                                    .foregroundStyle(Color(white: 0.43)).shadow(color: .white, radius: 0, y: 1))
                                .frame(width: thumb, height: 46)
                                .offset(x: 2 + x)
                                .gesture(DragGesture(minimumDistance: 0, coordinateSpace: .named("lock-track"))
                                    .onChanged { drag = $0.translation.width }
                                    .onEnded { value in
                                        if value.translation.width >= travel * 0.96 {
                                            unlock()
                                        } else {
                                            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.2)) { drag = 0 }
                                        }
                                    })
                        }
                        .coordinateSpace(name: "lock-track")
                        .accessibilityRepresentation {
                            Button("Slide to unlock", action: unlock)
                        }
                    }
                    .frame(height: 50).padding(.horizontal, 18).padding(.vertical, 22)
                    .background(glass.ignoresSafeArea(edges: .bottom))
                    .overlay(alignment: .top) { Color.white.opacity(0.4).frame(height: 1) }
                }
            }
        }.foregroundStyle(.white).preferredColorScheme(.dark)
    }
}

struct ClassicRemoveBadge: View {
    var body: some View {
        Circle()
            .fill(LinearGradient(colors: [Color(white: 0.33), .black, Color(white: 0.15)],
                                 startPoint: .top, endPoint: .bottom))
            .overlay(Circle().strokeBorder(.white, lineWidth: 2))
            .overlay(Image(systemName: "xmark").font(.system(size: 12, weight: .bold)).foregroundStyle(.white))
            .frame(width: 23, height: 23)
            .shadow(color: .black.opacity(0.65), radius: 1, y: 1)
    }
}

struct ClassicDeleteAlert: View {
    let name: String
    let cancel: () -> Void
    let delete: () -> Void
    @AccessibilityFocusState private var focused: Bool

    var body: some View {
        ZStack {
            Color.black.opacity(0.4).ignoresSafeArea().onTapGesture(perform: cancel)
            VStack(spacing: 9) {
                Text("Delete “\(name)”?").font(.custom("HelveticaNeue-Bold", size: 18))
                    .accessibilityFocused($focused)
                Text("Remove “\(name)” from your library?")
                    .font(.custom("HelveticaNeue", size: 16))
                HStack(spacing: 6) {
                    Button(action: cancel) { Text("Cancel").fontWeight(.bold).frame(maxWidth: .infinity) }
                    Button(action: delete) { Text("Delete").frame(maxWidth: .infinity) }
                }
                .buttonStyle(ClassicBarButton(alert: true))
            }
            .multilineTextAlignment(.center).foregroundStyle(.white)
            .shadow(color: .black.opacity(0.65), radius: 0, y: -1)
            .padding(.horizontal, 8).padding(.top, 18).padding(.bottom, 4).frame(width: 284)
            .background(
                RoundedRectangle(cornerRadius: 12)
                    .fill(LinearGradient(stops: [
                        .init(color: ClassicChrome.color(99, 116, 154).opacity(0.96), location: 0),
                        .init(color: ClassicChrome.color(61, 80, 123).opacity(0.95), location: 0.34),
                        .init(color: ClassicChrome.color(39, 57, 96).opacity(0.96), location: 0.35),
                        .init(color: ClassicChrome.color(27, 43, 78).opacity(0.96), location: 1)
                    ], startPoint: .top, endPoint: .bottom))
            )
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.8), lineWidth: 2))
            .shadow(color: .black.opacity(0.55), radius: 5, y: 3)
            .accessibilityAddTraits(.isModal)
        }
        .onAppear { focused = true }
        .accessibilityAction(.escape, cancel)
    }
}
