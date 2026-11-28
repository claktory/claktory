// Links dragged out of the window, on an iPad: a long press on a link
// button lifts it as the system's own drag item, its web address, so it
// can be dropped into Split View or Slide Over (where Safari opens it),
// on another app, or wherever a link goes. Flutter can't be asked what's
// under a finger while a drag begins, so it tells this where its
// draggable links are (lib/ipad/link_drag.dart), in the view's points, as
// they move; anywhere else the interaction lifts nothing and the touch
// stays Flutter's.
import Flutter
import UIKit

struct DragLink: Equatable {
  let rect: CGRect
  let url: URL
  let label: String

  /// One of the regions Flutter sent; nil for anything but a web address.
  init?(_ map: [String: Any]) {
    guard let x = map["x"] as? Double, let y = map["y"] as? Double,
      let w = map["w"] as? Double, let h = map["h"] as? Double,
      let text = map["url"] as? String, let url = URL(string: text),
      let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http",
      url.host?.isEmpty == false
    else { return nil }
    rect = CGRect(x: x, y: y, width: w, height: h)
    self.url = url
    label = map["label"] as? String ?? url.host ?? text
  }

  /// The link at [point], the last given winning where two overlap.
  static func at(_ point: CGPoint, in links: [DragLink]) -> DragLink? {
    links.last { $0.rect.contains(point) }
  }
}

final class DragOut: NSObject, FlutterSceneLifeCycleDelegate, UIDragInteractionDelegate {
  static let shared = DragOut()

  private(set) var links: [DragLink] = []
  private weak var view: UIView?
  private var interaction: UIDragInteraction?

  func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "factory/drag", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self, call.method == "setLinks" else { return result(FlutterMethodNotImplemented) }
      self.links = (call.arguments as? [[String: Any]] ?? []).compactMap(DragLink.init)
      result(nil)
    }
  }

  func sceneDidBecomeActive(_ scene: UIScene) {
    attach(to: scene)
  }

  func sceneWillEnterForeground(_ scene: UIScene) {
    attach(to: scene)
  }

  private func attach(to scene: UIScene) {
    guard UIDevice.current.userInterfaceIdiom == .pad,
      !ProcessInfo.processInfo.isiOSAppOnMac,
      let windows = (scene as? UIWindowScene)?.windows,
      let view = (windows.first(where: \.isKeyWindow) ?? windows.first)?.rootViewController?.view,
      view !== self.view
    else { return }
    if let interaction, let old = self.view { old.removeInteraction(interaction) }
    let interaction = UIDragInteraction(delegate: self)
    interaction.isEnabled = true
    view.addInteraction(interaction)
    self.view = view
    self.interaction = interaction
  }

  /// What a drag of [link] carries: its address, and the same as a web
  /// page to browse, so a drop at the screen's edge opens it in Safari.
  static func item(for link: DragLink) -> UIDragItem {
    let provider = NSItemProvider(object: link.url as NSURL)
    let activity = NSUserActivity(activityType: NSUserActivityTypeBrowsingWeb)
    activity.webpageURL = link.url
    activity.title = link.label
    provider.registerObject(activity, visibility: .all)
    provider.suggestedName = link.label
    let item = UIDragItem(itemProvider: provider)
    item.localObject = link.url
    return item
  }

  func dragInteraction(
    _ interaction: UIDragInteraction, itemsForBeginning session: UIDragSession
  ) -> [UIDragItem] {
    guard let view = interaction.view,
      let link = DragLink.at(session.location(in: view), in: links)
    else { return [] }
    return [Self.item(for: link)]
  }

  /// The lifted link: a pill with its words where the button was, not a
  /// picture of the whole window (the interaction's own preview).
  func dragInteraction(
    _ interaction: UIDragInteraction, previewForLifting item: UIDragItem,
    session: UIDragSession
  ) -> UITargetedDragPreview? {
    guard let view = interaction.view, let url = item.localObject as? URL,
      let link = links.last(where: { $0.url == url })
    else { return nil }
    let pill = UILabel()
    pill.text = "  \(link.label) ↗  "
    pill.font = .preferredFont(forTextStyle: .body)
    pill.adjustsFontForContentSizeCategory = true
    pill.textColor = .label
    pill.backgroundColor = .secondarySystemBackground
    pill.sizeToFit()
    pill.frame.size.height = max(pill.frame.height + 12, 44)
    pill.frame.size.width = min(pill.frame.width, max(view.bounds.width - 32, 120))
    pill.textAlignment = .center
    pill.layer.cornerRadius = 10
    pill.layer.masksToBounds = true
    let parameters = UIDragPreviewParameters()
    parameters.visiblePath = UIBezierPath(roundedRect: pill.bounds, cornerRadius: 10)
    let target = UIDragPreviewTarget(
      container: view, center: CGPoint(x: link.rect.midX, y: link.rect.midY))
    return UITargetedDragPreview(view: pill, parameters: parameters, target: target)
  }

  /// Nothing moves inside this app: a link dropped back on the window is
  /// Drop's to take, as one from another app.
  func dragInteraction(
    _ interaction: UIDragInteraction, sessionAllowsMoveOperation session: UIDragSession
  ) -> Bool {
    false
  }
}
