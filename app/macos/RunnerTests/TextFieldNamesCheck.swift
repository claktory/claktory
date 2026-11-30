// Checks TextFieldNames.swift without the app or the Flutter engine, with
// stand-ins named as the engine's own classes:
//
//   cd app/macos && swiftc -parse-as-library -o /tmp/text-field-names-check \
//     Runner/TextFieldNames.swift RunnerTests/TextFieldNamesCheck.swift \
//     && /tmp/text-field-names-check
import AppKit

/// The engine's hidden field: its frame is where the engine puts the text
/// field, in its window.
@objc(FlutterTextField)
final class EngineField: NSTextField {
  var place = CGRect.zero
  override var frame: NSRect {
    get { place }
    set { super.frame = newValue }
  }
}

@objc(FlutterView)
final class EngineView: NSView {}

/// The engine's text input view, which has the keyboard while a field is
/// typed in.
@objc(FlutterTextInputPlugin)
final class EngineInput: NSTextView {}

@main
enum TextFieldNamesCheck {
  static func main() {
    var failures = 0
    func check(_ ok: Bool, _ what: String, line: Int = #line) {
      if !ok {
        failures += 1
        print("FAILED (line \(line)): \(what)")
      }
    }

    // The message: six values a field.
    let parsed = TextFieldNames.parse([
      10.0, 20.0, 300.0, 40.0, "Search", false, 0, 0, 1, 1, "Name", true,
    ])
    check(
      parsed == [
        .init(rect: CGRect(x: 10, y: 20, width: 300, height: 40), name: "Search"),
        .init(rect: CGRect(x: 0, y: 0, width: 1, height: 1), name: "Name", focused: true),
      ], "each field's place, name and focus")
    check(TextFieldNames.focusedName(in: parsed ?? []) == "Name", "the focused one")
    check(TextFieldNames.parse([1.0, 2.0, 3.0]) == nil, "a cut-short message is refused")
    check(
      TextFieldNames.parse([1.0, 2.0, 3.0, 4.0, 5, false]) == nil, "a name that isn't text is refused")
    check(TextFieldNames.parse([]) == [], "no fields")

    // The nearest within two pixels on every edge, else none.
    let named: [TextFieldNames.Named] = [
      .init(rect: CGRect(x: 100, y: 100, width: 200, height: 40), name: "Search"),
      .init(rect: CGRect(x: 101, y: 100, width: 200, height: 40), name: "Nearer"),
      .init(rect: CGRect(x: 100, y: 200, width: 200, height: 40), name: "Below"),
    ]
    check(
      TextFieldNames.name(at: CGRect(x: 101.4, y: 100, width: 200, height: 40), in: named) == "Nearer",
      "the nearest")
    check(
      TextFieldNames.name(at: CGRect(x: 100, y: 201.5, width: 200, height: 40), in: named) == "Below",
      "within the tolerance")
    check(
      TextFieldNames.name(at: CGRect(x: 100, y: 100, width: 205, height: 40), in: named) == nil,
      "a field of another size has no name")
    check(TextFieldNames.name(at: .zero, in: []) == nil, "nothing sent")

    // The engine's steps undone: its place in physical pixels from the view's
    // top left, flipped, out of backing pixels, into the window.
    let container = NSView(frame: CGRect(x: 0, y: 0, width: 800, height: 600))
    let flutterView = EngineView(frame: CGRect(x: 30, y: 50, width: 700, height: 500))
    container.addSubview(flutterView)
    let physical = CGRect(x: 120, y: 64, width: 600, height: 88)
    func engineFrame(_ rect: CGRect) -> CGRect {
      let flipped = CGRect(x: rect.minX, y: -rect.minY - rect.height, width: rect.width, height: rect.height)
      return flutterView.convert(flutterView.convertFromBacking(flipped), to: nil)
    }
    let place = TextFieldNames.enginePlace(of: engineFrame(physical), in: flutterView)
    check(abs(place.minX - physical.minX) < 0.01 && abs(place.minY - physical.minY) < 0.01,
      "the place comes back: \(place)")
    check(abs(place.width - physical.width) < 0.01 && abs(place.height - physical.height) < 0.01,
      "the size comes back: \(place)")

    // VoiceOver's label: the name sent for the field's place.
    TextFieldNames.nameEngineFields()
    let field = EngineField(frame: .zero)
    field.place = engineFrame(physical)
    container.addSubview(field, positioned: .below, relativeTo: flutterView)
    TextFieldNames.named = [.init(rect: physical, name: "Message June")]
    check(field.accessibilityLabel() == "Message June", "the field is named")
    TextFieldNames.named = [.init(rect: physical.offsetBy(dx: 0, dy: 60), name: "Other")]
    check(field.accessibilityLabel() == nil, "none sent for its place: as before")
    field.setAccessibilityLabel("Its own")
    check(field.accessibilityLabel() == "Its own", "a label of its own still answers")
    TextFieldNames.named = [.init(rect: physical, name: "Message June")]
    check(field.accessibilityLabel() == "Message June", "the name sent wins")
    let plain = NSTextField(frame: .zero)
    plain.setAccessibilityLabel("Plain")
    check(plain.accessibilityLabel() == "Plain", "other text fields are left alone")

    // The text input view, while a field is typed in: the focused field's name.
    let input = EngineInput(frame: .zero)
    TextFieldNames.named = [
      .init(rect: physical, name: "Search"),
      .init(rect: physical.offsetBy(dx: 0, dy: 60), name: "Message June", focused: true),
    ]
    check(input.accessibilityLabel() == "Message June", "named for the field being typed in")
    TextFieldNames.named = [.init(rect: physical, name: "Search")]
    check(input.accessibilityLabel() == nil, "none focused: as before")
    let plainView = NSTextView(frame: .zero)
    TextFieldNames.named = [.init(rect: physical, name: "Search", focused: true)]
    check(plainView.accessibilityLabel() == nil, "other text views are left alone")

    if failures > 0 {
      print("\(failures) failed")
      exit(1)
    }
    print("TextFieldNames: all checks passed")
  }
}
