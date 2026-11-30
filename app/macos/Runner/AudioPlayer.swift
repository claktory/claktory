// Plays sound back (app/lib/audio.dart), on the Mac and the iPhone: the
// iPhone's Runner builds this same file. One at a time, from a file on this
// device, with AVAudioPlayer: a voice message, or a sound file a viewer
// shows.
//
// factory/audio:
// - "play" ({path, fromMs, kind, title, subtitle}): starts that file, or
//   resumes it from fromMs; whatever played before stops. kind "voice" (a
//   voice message) or "file" (a viewer's sound file, named by title and
//   subtitle on the Lock Screen, in Control Center and in the Mac's Now
//   Playing). Fails with "failed" when the file can't be played.
// - "prepare" ({path}): its length, {durationMs}, without playing it; fails
//   with "failed" when it can't be played.
// - "pause", "seek" (ms), "rate" (0.5 to 2), "stop".
// factory/audio/events: while one plays, about every 100 ms, and on every
// change, its controls elsewhere (the Lock Screen, headphones, the Mac's
// media keys) included: {path, positionMs, durationMs, rate, state:
// "playing" | "paused" | "ended" | "stopped"}.

import AVFoundation
import MediaPlayer

#if os(macOS)
  import FlutterMacOS
#else
  import Flutter
#endif

final class AudioPlayer: NSObject, AVAudioPlayerDelegate, FlutterStreamHandler {
  /// Kept for the app's lifetime, once registered.
  private static var shared: AudioPlayer?

  static func register(with messenger: FlutterBinaryMessenger) {
    shared = AudioPlayer(messenger: messenger)
  }

  /// What plays: a voice message, or a sound file a viewer shows.
  private enum Kind: String {
    case voice
    case file

    var unplayable: String {
      switch self {
      case .voice: return "This recording can't be played."
      case .file: return "This file can't be played."
      }
    }
  }

  /// How far the Lock Screen's and headphones' skip buttons go.
  private static let skip: TimeInterval = 15

  private let channel: FlutterMethodChannel
  private let events: FlutterEventChannel
  private var sink: FlutterEventSink?
  private var player: AVAudioPlayer?
  private var path: String?
  private var kind = Kind.voice
  private var title = ""
  private var subtitle = ""
  private var rate: Float = 1
  private var ticker: Timer?
  private var remoteReady = false
  #if os(iOS)
    /// Paused by a call or Siri, to play on when it ends.
    private var interrupted = false
  #endif

  private init(messenger: FlutterBinaryMessenger) {
    channel = FlutterMethodChannel(name: "factory/audio", binaryMessenger: messenger)
    events = FlutterEventChannel(name: "factory/audio/events", binaryMessenger: messenger)
    super.init()
    channel.setMethodCallHandler { [weak self] call, result in
      self?.handle(call, result)
    }
    events.setStreamHandler(self)
    #if os(iOS)
      observeSession()
    #endif
  }

  func onListen(withArguments arguments: Any?, eventSink: @escaping FlutterEventSink)
    -> FlutterError?
  {
    sink = eventSink
    return nil
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    sink = nil
    return nil
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    let arguments = call.arguments as? [String: Any]
    switch call.method {
    case "play":
      let kind = Kind(rawValue: arguments?["kind"] as? String ?? "") ?? .voice
      guard let path = arguments?["path"] as? String else {
        return result(FlutterError(code: "failed", message: kind.unplayable, details: nil))
      }
      let from = (arguments?["fromMs"] as? NSNumber)?.doubleValue ?? 0
      play(
        path, from: from / 1000, kind: kind,
        title: arguments?["title"] as? String ?? "",
        subtitle: arguments?["subtitle"] as? String ?? "", result)
    case "prepare":
      guard let path = arguments?["path"] as? String else {
        return result(FlutterError(code: "failed", message: Kind.file.unplayable, details: nil))
      }
      prepare(path, result)
    case "pause":
      pause()
      result(nil)
    case "seek":
      if let ms = (call.arguments as? NSNumber)?.doubleValue { seek(to: ms / 1000) }
      result(nil)
    case "rate":
      if let value = (call.arguments as? NSNumber)?.floatValue {
        rate = max(0.5, min(2, value))
        player?.rate = rate
        if let player { report(player.isPlaying ? "playing" : "paused") }
        nowPlaying()
      }
      result(nil)
    case "stop":
      stop()
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func play(
    _ path: String, from seconds: TimeInterval, kind: Kind, title: String, subtitle: String,
    _ result: @escaping FlutterResult
  ) {
    if path != self.path || player == nil {
      stop()
      do {
        let player = try AVAudioPlayer(contentsOf: URL(fileURLWithPath: path))
        player.delegate = self
        player.enableRate = true
        player.prepareToPlay()
        self.player = player
        self.path = path
        rate = 1
      } catch {
        return result(FlutterError(code: "failed", message: kind.unplayable, details: nil))
      }
    }
    self.kind = kind
    self.title = title
    self.subtitle = subtitle
    guard let player else { return result(nil) }
    #if os(iOS)
      interrupted = false
      do {
        try prepareSession()
      } catch {
        return result(FlutterError(code: "failed", message: kind.unplayable, details: nil))
      }
    #endif
    player.currentTime = max(0, min(player.duration, seconds))
    player.rate = rate
    guard player.play() else {
      return result(FlutterError(code: "failed", message: kind.unplayable, details: nil))
    }
    ticker?.invalidate()
    ticker = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
      self?.report("playing")
    }
    report("playing")
    nowPlaying()
    result(nil)
  }

  /// [path]'s length, without playing it or stopping what plays.
  private func prepare(_ path: String, _ result: @escaping FlutterResult) {
    if path == self.path, let player {
      return result(["durationMs": Int(player.duration * 1000)])
    }
    guard let probe = try? AVAudioPlayer(contentsOf: URL(fileURLWithPath: path)) else {
      return result(FlutterError(code: "failed", message: Kind.file.unplayable, details: nil))
    }
    result(["durationMs": Int(probe.duration * 1000)])
  }

  private func pause() {
    guard let player else { return }
    player.pause()
    stopTicking()
    report("paused")
    nowPlaying()
  }

  /// Plays on from where it paused: from the Lock Screen or headphones.
  private func resume() -> Bool {
    guard let player, let path else { return false }
    var played = false
    play(
      path, from: player.currentTime, kind: kind, title: title, subtitle: subtitle
    ) { outcome in played = !(outcome is FlutterError) }
    return played
  }

  private func seek(to seconds: TimeInterval) {
    guard let player else { return }
    player.currentTime = max(0, min(player.duration, seconds))
    report(player.isPlaying ? "playing" : "paused")
    nowPlaying()
  }

  /// Done with what played, telling the app.
  private func stop() {
    guard let player else { return }
    player.stop()
    stopTicking()
    report("stopped")
    self.player = nil
    path = nil
    nowPlaying()
    #if os(iOS)
      endSession()
    #endif
  }

  private func stopTicking() {
    ticker?.invalidate()
    ticker = nil
  }

  private func report(_ state: String) {
    guard let player, let path else { return }
    sink?([
      "path": path,
      "positionMs": Int(player.currentTime * 1000),
      "durationMs": Int(player.duration * 1000),
      "rate": Double(rate),
      "state": state,
    ])
  }

  func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
    guard player === self.player, let path else { return }
    stopTicking()
    sink?([
      "path": path,
      "positionMs": Int(player.duration * 1000),
      "durationMs": Int(player.duration * 1000),
      "rate": Double(rate),
      "state": "ended",
    ])
    self.player = nil
    self.path = nil
    nowPlaying()
    #if os(iOS)
      endSession()
    #endif
  }

  // A sound file's Now Playing: its name on the Lock Screen and in Control
  // Center (the Mac's menu bar), where play, pause, skip and the scrubber
  // work as they do in the app. A voice message has none, as in Messages.

  private func nowPlaying() {
    let center = MPNowPlayingInfoCenter.default()
    guard let player, kind == .file else {
      if center.nowPlayingInfo != nil { center.nowPlayingInfo = nil }
      #if os(macOS)
        center.playbackState = .stopped
      #endif
      remoteCommands(enabled: false)
      return
    }
    var info: [String: Any] = [
      MPMediaItemPropertyTitle: title,
      MPMediaItemPropertyPlaybackDuration: player.duration,
      MPNowPlayingInfoPropertyElapsedPlaybackTime: player.currentTime,
      MPNowPlayingInfoPropertyPlaybackRate: player.isPlaying ? Double(rate) : 0,
      MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
      MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
    ]
    if !subtitle.isEmpty { info[MPMediaItemPropertyArtist] = subtitle }
    center.nowPlayingInfo = info
    #if os(macOS)
      center.playbackState = player.isPlaying ? .playing : .paused
    #endif
    remoteCommands(enabled: true)
  }

  private func remoteCommands(enabled: Bool) {
    if !remoteReady {
      guard enabled else { return }
      remoteReady = true
      let commands = MPRemoteCommandCenter.shared()
      commands.playCommand.addTarget { [weak self] _ in
        self?.resume() == true ? .success : .commandFailed
      }
      commands.pauseCommand.addTarget { [weak self] _ in
        guard let self, self.player != nil else { return .noActionableNowPlayingItem }
        self.pause()
        return .success
      }
      commands.togglePlayPauseCommand.addTarget { [weak self] _ in
        guard let self, let player = self.player else { return .noActionableNowPlayingItem }
        if player.isPlaying {
          self.pause()
          return .success
        }
        return self.resume() ? .success : .commandFailed
      }
      commands.skipForwardCommand.preferredIntervals = [NSNumber(value: Self.skip)]
      commands.skipForwardCommand.addTarget { [weak self] _ in
        guard let self, let player = self.player else { return .noActionableNowPlayingItem }
        self.seek(to: player.currentTime + Self.skip)
        return .success
      }
      commands.skipBackwardCommand.preferredIntervals = [NSNumber(value: Self.skip)]
      commands.skipBackwardCommand.addTarget { [weak self] _ in
        guard let self, let player = self.player else { return .noActionableNowPlayingItem }
        self.seek(to: player.currentTime - Self.skip)
        return .success
      }
      commands.changePlaybackPositionCommand.addTarget { [weak self] event in
        guard let self, self.player != nil,
          let event = event as? MPChangePlaybackPositionCommandEvent
        else { return .noActionableNowPlayingItem }
        self.seek(to: event.positionTime)
        return .success
      }
    }
    let commands = MPRemoteCommandCenter.shared()
    for command in [
      commands.playCommand, commands.pauseCommand, commands.togglePlayPauseCommand,
      commands.skipForwardCommand, commands.skipBackwardCommand,
      commands.changePlaybackPositionCommand,
    ] {
      command.isEnabled = enabled
    }
  }

  #if os(iOS)
    // The iPhone's audio session: playback plays even with the ring switch
    // on silent and on with the screen locked (the app's audio background
    // mode), and lets other apps' audio resume after.

    private func prepareSession() throws {
      let session = AVAudioSession.sharedInstance()
      try session.setCategory(.playback, mode: kind == .voice ? .spokenAudio : .default)
      try session.setActive(true)
    }

    private func endSession() {
      try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    /// A call or Siri pauses what plays, and so does unplugging headphones
    /// (or AirPods leaving), as everywhere on the iPhone: rather than go on
    /// out loud. The app hears it paused, to play on from there. A sound
    /// file plays on by itself once a call ends, as Music does.
    private func observeSession() {
      let center = NotificationCenter.default
      center.addObserver(
        forName: AVAudioSession.interruptionNotification, object: nil, queue: .main
      ) { [weak self] note in
        guard let self,
          let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
          let type = AVAudioSession.InterruptionType(rawValue: raw)
        else { return }
        switch type {
        case .began:
          if self.pauseBySystem() { self.interrupted = true }
        case .ended:
          let options = AVAudioSession.InterruptionOptions(
            rawValue: note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0)
          if self.interrupted, self.kind == .file, options.contains(.shouldResume) {
            _ = self.resume()
          }
          self.interrupted = false
        @unknown default:
          break
        }
      }
      center.addObserver(
        forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main
      ) { [weak self] note in
        guard let raw = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
          AVAudioSession.RouteChangeReason(rawValue: raw) == .oldDeviceUnavailable
        else { return }
        self?.interrupted = false
        _ = self?.pauseBySystem()
      }
    }

    /// Pauses what plays; whether anything was.
    private func pauseBySystem() -> Bool {
      guard let player, player.isPlaying || ticker != nil else { return false }
      pause()
      return true
    }
  #endif
}
