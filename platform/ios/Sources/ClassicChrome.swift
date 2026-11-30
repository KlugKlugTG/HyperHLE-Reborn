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
    static let rowFont = Font.custom("HelveticaNeue-Bold", size: 17, relativeTo: .body)
}

struct ClassicStripes: View {
    var body: some View {
        Canvas { ctx, size in
            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(ClassicChrome.color(214, 219, 228)))
            for x in stride(from: CGFloat.zero, to: size.width, by: 7) {
                ctx.fill(Path(CGRect(x: x, y: 0, width: 2, height: size.height)),
                         with: .color(ClassicChrome.color(205, 210, 219)))
                ctx.fill(Path(CGRect(x: x + 2, y: 0, width: 1, height: size.height)),
                         with: .color(ClassicChrome.color(209, 214, 223)))
            }
        }
        .accessibilityHidden(true)
    }
}

struct ClassicBarButton: ButtonStyle {
    var prominent = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.custom("HelveticaNeue-Bold", size: 12))
            .foregroundStyle(.white)
            .shadow(color: .black.opacity(0.55), radius: 0, y: -1)
            .padding(.horizontal, 9)
            .frame(minWidth: 30, minHeight: 29)
            .background(prominent || configuration.isPressed ? ClassicChrome.selected : ClassicChrome.button)
            .clipShape(RoundedRectangle(cornerRadius: 5))
            .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(.black.opacity(0.38)))
            .shadow(color: .white.opacity(0.5), radius: 0, y: 1)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack {
                configuration.label
                Spacer(minLength: 6)
                ZStack {
                    Capsule().fill(LinearGradient(colors: configuration.isOn
                        ? [ClassicChrome.color(30, 80, 155), ClassicChrome.color(74, 159, 235)]
                        : [Color(white: 0.72), Color(white: 0.96)], startPoint: .top, endPoint: .bottom))
                    Capsule().strokeBorder(.black.opacity(0.28))
                    Text(configuration.isOn ? "ON" : "OFF")
                        .font(.custom("HelveticaNeue-Bold", size: 16))
                        .foregroundStyle(configuration.isOn ? .white : Color(white: 0.42))
                        .offset(x: configuration.isOn ? -13 : 13)
                    Circle()
                        .fill(LinearGradient(colors: [.white, Color(white: 0.82), .white],
                                             startPoint: .top, endPoint: .bottom))
                        .overlay(Circle().strokeBorder(.gray))
                        .frame(width: 27, height: 27)
                        .offset(x: configuration.isOn ? 26 : -26)
                }
                .frame(width: 79, height: 27)
                .opacity(enabled ? 1 : 0.5)
                .animation(reduceMotion ? nil : .interpolatingSpring(stiffness: 390, damping: 38),
                           value: configuration.isOn)
                .accessibilityHidden(true)
            }
            .classicRow()
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation {
            Toggle(isOn: Binding(get: { configuration.isOn }, set: { configuration.isOn = $0 })) { configuration.label }.toggleStyle(.switch)
        }
    }
}

struct ClassicBack: View {
    @Environment(\.dismiss) private var dismiss
    let title: String

    var body: some View {
        Button { dismiss() } label: {
            HStack(spacing: 3) {
                Image(systemName: "chevron.left")
                Text(title)
            }
        }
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
