// Dragging out of the window, on an iPad: a long press on a link button
// lifts it as the system's own drag item, its web address, so it can be
// dropped into Split View or Slide Over (where Safari opens it), on another
// app, or wherever a link goes; one on a file's tile lifts that file, which
// the app fetches from its Claktory only once it's dropped (the drop's own
// progress and Cancel show while it comes). Flutter can't be asked what's
// under a finger while a drag begins, so it tells this where its
// draggable things are (lib/ipad/link_drag.dart), in the view's points, as
// they move; anywhere else the interaction lifts nothing and the touch
// stays Flutter's. On `factory/drag`:
//
// - `setLinks` [{x, y, w, h, label, url | path}], from the app: what can be
//   lifted, and where.
// - `fetchFile` {ticket, path}, to the app, once a file is dropped: answered
//   with the path of a copy in a folder of its own, which goes once the
//   drop has it; `fetchProgress` {ticket, received, size} from the app while
//   it comes, and `cancelFetch` ticket to it when the drop is cancelled.
import Flutter
import UIKit
import UniformTypeIdentifiers

struct DragRegion {
  enum Content: Equatable {
    case web(URL)
    case file(path: String)
  }

  let rect: CGRect
  let content: Content
  let label: String

  /// One of the regions Flutter sent; nil for an address that isn't the
  /// web's, or one with nothing to lift.
  init?(_ map: [String: Any]) {
    guard let x = map["x"] as? Double, let y = map["y"] as? Double,
      let w = map["w"] as? Double, let h = map["h"] as? Double
    else { return nil }
    if let text = map["url"] as? String {
      guard let url = URL(string: text),
        let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http",
        url.host?.isEmpty == false
      else { return nil }
      content = .web(url)
      label = map["label"] as? String ?? url.host ?? text
    } else if let path = map["path"] as? String, !path.isEmpty {
      content = .file(path: path)
      label = map["label"] as? String ?? (path as NSString).lastPathComponent
    } else {
      return nil
    }
    rect = CGRect(x: x, y: y, width: w, height: h)
  }

  /// The region at [point], the last given winning where two overlap.
  static func at(_ point: CGPoint, in regions: [DragRegion]) -> DragRegion? {
    regions.last { $0.rect.contains(point) }
  }
}

final class DragOut: NSObject, FlutterSceneLifeCycleDelegate, UIDragInteractionDelegate {
  static let shared = DragOut()

  /// Fetches the file at a path for a drop, telling [progress] how much has
  /// come, then hands over where the copy is, or why there's none.
  typealias Fetch = (
    _ path: String, _ progress: Progress, _ done: @escaping (Result<URL, Error>) -> Void
  ) -> Void

  private(set) var regions: [DragRegion] = []
  private weak var view: UIView?
  private var interaction: UIDragInteraction?
  private var channel: FlutterMethodChannel?
  private var fetches: [Int: Progress] = [:]
  private var nextTicket = 1

  func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "factory/drag", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self else { return result(nil) }
      switch call.method {
      case "setLinks":
        self.regions = (call.arguments as? [[String: Any]] ?? []).compactMap(DragRegion.init)
        result(nil)
      case "fetchProgress":
        if let arguments = call.arguments as? [String: Any],
          let ticket = arguments["ticket"] as? Int,
          let progress = self.fetches[ticket],
          let received = arguments["received"] as? Int,
          let size = arguments["size"] as? Int
        {
          progress.totalUnitCount = Int64(size)
          progress.completedUnitCount = Int64(min(received, size))
        }
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    self.channel = channel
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

  /// Asks the app for the file at [path], dropped somewhere.
  private func fetch(
    _ path: String, _ progress: Progress, _ done: @escaping (Result<URL, Error>) -> Void
  ) {
    DispatchQueue.main.async { [weak self] in
      guard let self, let channel = self.channel else {
        return done(.failure(Self.failure("Claktory isn't ready to send it.")))
      }
      let ticket = self.nextTicket
      self.nextTicket += 1
      self.fetches[ticket] = progress
      progress.cancellationHandler = { [weak self] in
        DispatchQueue.main.async { self?.channel?.invokeMethod("cancelFetch", arguments: ticket) }
      }
      channel.invokeMethod("fetchFile", arguments: ["ticket": ticket, "path": path]) {
        [weak self] result in
        self?.fetches[ticket] = nil
        if let local = result as? String {
          done(.success(URL(fileURLWithPath: local)))
        } else {
          let message = (result as? FlutterError)?.message ?? "Couldn't get the file from Claktory."
          done(.failure(Self.failure(message)))
        }
      }
    }
  }

  private static func failure(_ message: String) -> Error {
    NSError(domain: "Claktory", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
  }

  /// What a drag of [region] carries. A link: its address, and the same as
  /// a web page to browse, so a drop at the screen's edge opens it in
  /// Safari. A file: the file, of its kind by its name, which [fetch] gets
  /// only when a drop asks for it; the copy's folder goes once the drop has
  /// its own.
  static func item(for region: DragRegion, fetch: @escaping Fetch) -> UIDragItem {
    let provider: NSItemProvider
    switch region.content {
    case .web(let url):
      provider = NSItemProvider(object: url as NSURL)
      let activity = NSUserActivity(activityType: NSUserActivityTypeBrowsingWeb)
      activity.webpageURL = url
      activity.title = region.label
      provider.registerObject(activity, visibility: .all)
    case .file(let path):
      provider = NSItemProvider()
      let kind = UTType(filenameExtension: (path as NSString).pathExtension) ?? .data
      provider.registerFileRepresentation(
        forTypeIdentifier: kind.identifier, fileOptions: [], visibility: .all
      ) { completion in
        let progress = Progress(totalUnitCount: -1)
        fetch(path, progress) { result in
          DispatchQueue.global(qos: .userInitiated).async {
            switch result {
            case .success(let copy):
              completion(copy, false, nil)
              let folder = copy.deletingLastPathComponent()
              if folder.deletingLastPathComponent().lastPathComponent == "claktory-share" {
                try? FileManager.default.removeItem(at: folder)
              }
            case .failure(let error):
              completion(nil, false, error)
            }
          }
        }
        return progress
      }
    }
    provider.suggestedName = region.label
    let item = UIDragItem(itemProvider: provider)
    item.localObject = region
    return item
  }

  func dragInteraction(
    _ interaction: UIDragInteraction, itemsForBeginning session: UIDragSession
  ) -> [UIDragItem] {
    guard let view = interaction.view,
      let region = DragRegion.at(session.location(in: view), in: regions)
    else { return [] }
    return [Self.item(for: region, fetch: { [weak self] in self?.fetch($0, $1, $2) })]
  }

  /// The lifted thing: a pill with its words where it was (a link's with
  /// ↗, leaving the app), not a picture of the whole window (the
  /// interaction's own preview).
  func dragInteraction(
    _ interaction: UIDragInteraction, previewForLifting item: UIDragItem,
    session: UIDragSession
  ) -> UITargetedDragPreview? {
    guard let view = interaction.view, let region = item.localObject as? DragRegion
    else { return nil }
    let pill = UILabel()
    if case .web = region.content {
      pill.text = "  \(region.label) ↗  "
    } else {
      pill.text = "  \(region.label)  "
    }
    pill.font = .preferredFont(forTextStyle: .body)
    pill.adjustsFontForContentSizeCategory = true
    pill.textColor = .label
    pill.backgroundColor = .secondarySystemBackground
    pill.sizeToFit()
    pill.frame.size.height = max(pill.frame.height + 12, 44)
    pill.frame.size.width = min(pill.frame.width, max(view.bounds.width - 32, 120))
    pill.textAlignment = .center
    pill.lineBreakMode = .byTruncatingMiddle
    pill.layer.cornerRadius = 10
    pill.layer.masksToBounds = true
    let parameters = UIDragPreviewParameters()
    parameters.visiblePath = UIBezierPath(roundedRect: pill.bounds, cornerRadius: 10)
    let target = UIDragPreviewTarget(
      container: view, center: CGPoint(x: region.rect.midX, y: region.rect.midY))
    return UITargetedDragPreview(view: pill, parameters: parameters, target: target)
  }

  /// Nothing moves: what's dropped elsewhere is a copy, and the window
  /// itself takes nothing of its own back (Drop refuses this app's drags).
  func dragInteraction(
    _ interaction: UIDragInteraction, sessionAllowsMoveOperation session: UIDragSession
  ) -> Bool {
    false
  }
}
