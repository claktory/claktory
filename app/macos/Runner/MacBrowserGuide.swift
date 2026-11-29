// The guide beside System Settings while macOS waits for the person to
// allow Claktory Browser (Claktory's browser on the Mac itself): a small
// floating panel that never takes focus, on the review panel's pattern
// (BrowserReviewPanel.swift), with its words from the app. Dart says when
// (lib/errands/mac_browser.dart's MacBrowserGuide):
// - "show" {title, body, row, waiting, open, cancel}: opens System Settings
//   at Login Items & Extensions and shows the guide beside its window.
// - "openSystemSettings": System Settings at that pane again.
// - "close": the guide goes.
// - "front": Claktory's window to the front, once the person has allowed it.
// The guide's Cancel comes back to Dart as "cancel".
import Cocoa
import FlutterMacOS
import ServiceManagement

final class MacBrowserGuide {
  private static var shared: MacBrowserGuide?

  static func register(with messenger: FlutterBinaryMessenger) {
    shared = MacBrowserGuide(messenger: messenger)
  }

  private let channel: FlutterMethodChannel
  private var panel: GuidePanel?
  private var placing: Timer?

  init(messenger: FlutterBinaryMessenger) {
    channel = FlutterMethodChannel(name: "claktory/mac-browser-guide", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, result in
      self?.handle(call, result)
    }
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    switch call.method {
    case "show":
      guard let words = call.arguments as? [String: String] else {
        return result(FlutterError(code: "bad", message: "the guide's words", details: nil))
      }
      show(words)
      result(nil)
    case "openSystemSettings":
      MacBrowserGuide.openLoginItems()
      result(nil)
    case "close":
      close()
      result(nil)
    case "front":
      NSApp.activate(ignoringOtherApps: true)
      NSApp.windows.first { $0 is MainFlutterWindow }?.makeKeyAndOrderFront(nil)
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  /// System Settings → General → Login Items & Extensions: the pane, not
  /// the row, which no app can open.
  static func openLoginItems() {
    if #available(macOS 13.0, *) {
      SMAppService.openSystemSettingsLoginItems()
    } else if let url = URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension") {
      NSWorkspace.shared.open(url)
    }
  }

  private func show(_ words: [String: String]) {
    ReviewStyle.registerFonts()
    let panel = self.panel ?? GuidePanel(
      open: { MacBrowserGuide.openLoginItems() },
      cancel: { [weak self] in
        self?.close()
        self?.channel.invokeMethod("cancel", arguments: nil)
      })
    self.panel = panel
    panel.render(words)
    MacBrowserGuide.openLoginItems()
    panel.place(beside: nil)
    panel.orderFrontRegardless()
    NSAccessibility.post(
      element: panel, notification: .announcementRequested,
      userInfo: [
        .announcement: "\(words["title"] ?? ""). \(words["body"] ?? "")",
        .priority: NSAccessibilityPriorityLevel.high.rawValue,
      ])
    // System Settings takes a moment to open: beside its window once it's
    // there.
    placing?.invalidate()
    var tries = 0
    placing = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] timer in
      tries += 1
      if let frame = GuidePanel.systemSettingsFrame() {
        self?.panel?.place(beside: frame)
        timer.invalidate()
      } else if tries >= 20 {
        timer.invalidate()
      }
    }
  }

  private func close() {
    placing?.invalidate()
    placing = nil
    panel?.close()
    panel = nil
  }
}

/// The guide: its title, what to do, a picture of System Settings' row
/// with its switch, "Waiting for you to turn it on…", and Open System
/// Settings and Cancel.
final class GuidePanel: NSPanel {
  static let width: CGFloat = 340

  private let stack = NSStackView()
  private let open: () -> Void
  private let cancel: () -> Void

  init(open: @escaping () -> Void, cancel: @escaping () -> Void) {
    self.open = open
    self.cancel = cancel
    super.init(
      contentRect: NSRect(x: 0, y: 0, width: GuidePanel.width, height: 200),
      styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
    isFloatingPanel = true
    level = .floating
    collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
    hidesOnDeactivate = false
    becomesKeyOnlyIfNeeded = true
    isReleasedWhenClosed = false
    backgroundColor = .clear
    isOpaque = false
    hasShadow = true
    isMovableByWindowBackground = true
    animationBehavior = .utilityWindow

    let box = NSView()
    box.wantsLayer = true
    box.layer?.cornerRadius = 14
    box.layer?.borderWidth = 1
    box.layer?.masksToBounds = true
    contentView = box
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = 10
    stack.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
    stack.translatesAutoresizingMaskIntoConstraints = false
    box.addSubview(stack)
    NSLayoutConstraint.activate([
      stack.leadingAnchor.constraint(equalTo: box.leadingAnchor),
      stack.trailingAnchor.constraint(equalTo: box.trailingAnchor),
      stack.topAnchor.constraint(equalTo: box.topAnchor),
      stack.bottomAnchor.constraint(equalTo: box.bottomAnchor),
      box.widthAnchor.constraint(equalToConstant: GuidePanel.width),
    ])
    setAccessibilityRole(.window)
    setAccessibilitySubrole(.floatingWindow)
  }

  override var canBecomeKey: Bool { true }
  override var canBecomeMain: Bool { false }

  func render(_ words: [String: String]) {
    stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
    let box = contentView!
    box.layer?.backgroundColor = ReviewStyle.sidebar.cgColor
    box.layer?.borderColor = ReviewStyle.hairline.cgColor
    let inner = GuidePanel.width - 32

    let title = label(words["title"] ?? "", ReviewStyle.font(15, .semibold), ReviewStyle.text)
    stack.addArrangedSubview(title)
    stack.addArrangedSubview(label(words["body"] ?? "", ReviewStyle.font(13), ReviewStyle.textMuted))

    // System Settings' row, as it looks once turned on.
    let name = label(words["row"] ?? "", ReviewStyle.font(13, .medium), ReviewStyle.text)
    let toggle = NSSwitch()
    toggle.state = .on
    toggle.isEnabled = false
    toggle.setAccessibilityElement(false)
    let spacer = NSView()
    spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
    let row = NSStackView(views: [name, spacer, toggle])
    row.edgeInsets = NSEdgeInsets(top: 8, left: 12, bottom: 8, right: 12)
    row.wantsLayer = true
    row.layer?.cornerRadius = 8
    row.layer?.backgroundColor = ReviewStyle.canvas.cgColor
    row.layer?.borderWidth = 1
    row.layer?.borderColor = ReviewStyle.hairline.cgColor
    row.translatesAutoresizingMaskIntoConstraints = false
    row.widthAnchor.constraint(equalToConstant: inner).isActive = true
    row.setAccessibilityElement(false)
    stack.addArrangedSubview(row)

    let spinner = NSProgressIndicator()
    spinner.style = .spinning
    spinner.controlSize = .small
    spinner.startAnimation(nil)
    let waiting = NSStackView(views: [
      spinner, label(words["waiting"] ?? "", ReviewStyle.font(13), ReviewStyle.textMuted),
    ])
    waiting.spacing = 8
    stack.addArrangedSubview(waiting)

    let link = GuideLink(words["open"] ?? "", action: open)
    let cancelButton = ReviewButton(words["cancel"] ?? "", primary: false, action: cancel)
    cancelButton.armed = true
    let gap = NSView()
    gap.setContentHuggingPriority(.defaultLow, for: .horizontal)
    let actions = NSStackView(views: [link, gap, cancelButton])
    actions.translatesAutoresizingMaskIntoConstraints = false
    stack.addArrangedSubview(actions)
    actions.widthAnchor.constraint(equalToConstant: inner).isActive = true

    setAccessibilityLabel(words["title"])
    box.layoutSubtreeIfNeeded()
    let size = box.fittingSize
    var frame = self.frame
    frame.origin.y += frame.height - size.height
    frame.size = size
    setFrame(frame, display: true)
  }

  /// Beside System Settings' window, on the side with room, its top with
  /// the window's; without one, the top right of the screen.
  func place(beside settings: NSRect?) {
    let size = frame.size
    let margin: CGFloat = 16
    let screen =
      NSScreen.screens.first { candidate in
        settings.map { candidate.frame.intersects($0) } ?? false
      } ?? NSScreen.main
    guard let area = screen?.visibleFrame else { return }
    guard let settings else {
      setFrameOrigin(NSPoint(x: area.maxX - size.width - margin, y: area.maxY - size.height - margin))
      return
    }
    let top = min(settings.maxY, area.maxY) - size.height
    let y = max(area.minY + margin, top)
    if settings.maxX + margin + size.width <= area.maxX {
      setFrameOrigin(NSPoint(x: settings.maxX + margin, y: y))
    } else if settings.minX - margin - size.width >= area.minX {
      setFrameOrigin(NSPoint(x: settings.minX - margin - size.width, y: y))
    } else {
      setFrameOrigin(NSPoint(x: area.maxX - size.width - margin, y: area.maxY - size.height - margin))
    }
  }

  /// System Settings' front window on screen, in Cocoa's coordinates; nil
  /// when there's none. Bounds only: no window titles or contents are read.
  static func systemSettingsFrame() -> NSRect? {
    guard
      let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]],
      let primary = NSScreen.screens.first
    else { return nil }
    for window in windows {
      guard let owner = window[kCGWindowOwnerName as String] as? String,
        owner == "System Settings" || owner == "System Preferences",
        window[kCGWindowLayer as String] as? Int == 0,
        let bounds = window[kCGWindowBounds as String] as? [String: CGFloat],
        let x = bounds["X"], let y = bounds["Y"], let w = bounds["Width"], let h = bounds["Height"]
      else { continue }
      return NSRect(x: x, y: primary.frame.height - y - h, width: w, height: h)
    }
    return nil
  }

  private func label(_ text: String, _ font: NSFont, _ color: NSColor) -> NSTextField {
    let label = NSTextField(wrappingLabelWithString: text)
    label.font = font
    label.textColor = color
    label.isSelectable = false
    label.preferredMaxLayoutWidth = GuidePanel.width - 32
    return label
  }
}

/// A link in the link colour, underlined, that never takes focus.
final class GuideLink: NSButton {
  private let action_: () -> Void

  init(_ title: String, action: @escaping () -> Void) {
    self.action_ = action
    super.init(frame: .zero)
    isBordered = false
    let link = ReviewStyle.color(ReviewStyle.dark ? 0x6AA8FF : 0x1F5FD1)
    attributedTitle = NSAttributedString(
      string: title,
      attributes: [
        .font: ReviewStyle.font(13, .medium),
        .foregroundColor: link,
        .underlineStyle: NSUnderlineStyle.single.rawValue,
      ])
    refusesFirstResponder = true
    target = self
    self.action = #selector(clicked)
    setAccessibilityRole(.link)
    setAccessibilityLabel(title)
  }

  required init?(coder: NSCoder) { fatalError() }

  override var acceptsFirstResponder: Bool { false }
  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

  @objc private func clicked() { action_() }
}
