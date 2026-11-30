import AppKit

#if canImport(FlutterMacOS)
  import FlutterMacOS
#endif

/// VoiceOver reads a Flutter text field as the hidden AppKit field the
/// engine keeps for it (FlutterTextField), and the one being typed in as
/// the engine's text input view (FlutterTextInputPlugin); the engine names
/// neither, so VoiceOver says only "text field" or "edit text". The app
/// sends each text field's name, place and focus after each frame that
/// changes them, while a screen reader is on (mac_text_field_names.dart,
/// `factory/text-field-names`): a field's label is the name of the one at
/// its place, and the text input view's the name of the one focused.
enum TextFieldNames {
  struct Named: Equatable {
    /// Where the engine places it: the view's physical pixels from its top left.
    let rect: CGRect
    let name: String
    var focused = false
  }

  /// The names as last sent.
  static var named: [Named] = []

  /// How far a field's place may be from the one sent, in physical pixels:
  /// both go through floating point.
  static let tolerance: CGFloat = 2

  /// The name of the field at [rect], if one was sent there: the nearest
  /// within [tolerance] on every edge.
  static func name(at rect: CGRect, in named: [Named]) -> String? {
    func distance(_ other: CGRect) -> CGFloat {
      max(
        abs(other.minX - rect.minX), abs(other.minY - rect.minY),
        abs(other.maxX - rect.maxX), abs(other.maxY - rect.maxY))
    }
    return named
      .filter { distance($0.rect) <= tolerance }
      .min { distance($0.rect) < distance($1.rect) }?
      .name
  }

  /// The name of the field being typed in, if one was sent.
  static func focusedName(in named: [Named]) -> String? {
    named.first { $0.focused }?.name
  }

  /// The names in the message the app sends: left, top, width, height,
  /// name and whether it's focused for each field, one after another. Nil
  /// when it isn't one.
  static func parse(_ arguments: Any?) -> [Named]? {
    guard let values = arguments as? [Any], values.count % 6 == 0 else { return nil }
    var named: [Named] = []
    for start in stride(from: 0, to: values.count, by: 6) {
      guard
        let left = (values[start] as? NSNumber)?.doubleValue,
        let top = (values[start + 1] as? NSNumber)?.doubleValue,
        let width = (values[start + 2] as? NSNumber)?.doubleValue,
        let height = (values[start + 3] as? NSNumber)?.doubleValue,
        let name = values[start + 4] as? String,
        let focused = values[start + 5] as? Bool
      else { return nil }
      named.append(
        Named(
          rect: CGRect(x: left, y: top, width: width, height: height), name: name, focused: focused))
    }
    return named
  }

  /// The place the engine gave [frame], a field's frame in its window, in
  /// [flutterView]: the engine's own steps undone (FlutterTextPlatformNode's
  /// GetFrame: its top flipped, out of backing pixels, into the window).
  static func enginePlace(of frame: CGRect, in flutterView: NSView) -> CGRect {
    let backing = flutterView.convertToBacking(flutterView.convert(frame, from: nil))
    return CGRect(
      x: backing.minX, y: -backing.minY - backing.height,
      width: backing.width, height: backing.height)
  }

  #if canImport(FlutterMacOS)
  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "factory/text-field-names", binaryMessenger: messenger)
    channel.setMethodCallHandler { call, result in
      guard call.method == "names" else { return result(FlutterMethodNotImplemented) }
      guard let named = parse(call.arguments) else {
        return result(FlutterError(code: "bad_names", message: "Not text fields' names.", details: nil))
      }
      TextFieldNames.named = named
      result(nil)
    }
    nameEngineFields()
  }
  #endif

  /// FlutterTextField answers VoiceOver's label with the name sent for its
  /// place, and FlutterTextInputPlugin with the focused field's; else each
  /// as any text field or text view does.
  static func nameEngineFields() {
    let selector = #selector(NSView.accessibilityLabel)
    typealias Label = @convention(c) (AnyObject, Selector) -> String?
    /// Gives [className] a label of its own: [named]'s, else what
    /// [superclass] answers.
    func override(
      _ className: String, of superclass: AnyClass, with named: @escaping (NSView) -> String?
    ) {
      guard
        let viewClass = NSClassFromString(className),
        let inherited = class_getInstanceMethod(superclass, selector)
      else { return }
      let fallback = unsafeBitCast(method_getImplementation(inherited), to: Label.self)
      let label: @convention(block) (NSView) -> String? = { view in
        named(view) ?? fallback(view, selector)
      }
      class_addMethod(
        viewClass, selector, imp_implementationWithBlock(label), method_getTypeEncoding(inherited))
    }
    if let flutterViewClass = NSClassFromString("FlutterView") {
      override("FlutterTextField", of: NSTextField.self) { field in
        guard
          let flutterView = field.superview?.subviews.first(where: { $0.isKind(of: flutterViewClass) })
        else { return nil }
        return name(at: enginePlace(of: field.frame, in: flutterView), in: named)
      }
    }
    override("FlutterTextInputPlugin", of: NSTextView.self) { _ in focusedName(in: named) }
  }
}
