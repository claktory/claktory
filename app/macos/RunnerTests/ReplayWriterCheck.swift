// Checks History's video encoder (Runner/ReplayWriter.swift's
// ReplayEncoder) without the app or Flutter:
//
//   cd app/macos && swiftc -o /tmp/replay-writer-check \
//     Runner/ReplayWriter.swift RunnerTests/ReplayWriterCheck.swift \
//     && /tmp/replay-writer-check
//
// REPLAY_KEEP=<path> keeps a copy of the MP4 it made.
//
// It makes a short MP4 in a fresh share folder, reads it back with
// AVFoundation (size, frames, length, a frame's colour), checks the file
// holds no metadata boxes, that bad sizes and frames are refused, and that
// cancel deletes the folder. Then one with sound: an AAC track as long as
// the video, each cue where it was put, a mono 44.1 kHz file converted, a
// loud sum soft-clipped, and bad sounds refused.
import AVFoundation
import Foundation

@main
enum ReplayWriterCheck {
  static func main() throws {
    var failures = 0
    func check(_ ok: Bool, _ what: String, line: Int = #line) {
      if !ok {
        failures += 1
        print("FAILED (line \(line)): \(what)")
      }
    }

    // Refused: odd, tiny or huge sizes, and a wrong fps.
    func refused(_ width: Int, _ height: Int, _ fps: Int) -> Bool {
      let url = try! ReplayEncoder.newFile()
      defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
      return (try? ReplayEncoder(url: url, width: width, height: height, fps: fps)) == nil
    }
    check(refused(101, 100, 30), "an odd width")
    check(refused(8, 8, 30), "too small")
    check(refused(1922, 1080, 30), "too big")
    check(refused(100, 100, 0), "no fps")
    check(refused(100, 100, 120), "too many fps")

    // In the share folder, a fresh one each time.
    let url = try ReplayEncoder.newFile()
    let folder = url.deletingLastPathComponent()
    check(folder.deletingLastPathComponent().lastPathComponent == "claktory-share", "share folder")
    check(url.lastPathComponent == "claktory-replay.mp4", "its name")
    check(try ReplayEncoder.newFile().deletingLastPathComponent() != folder, "a fresh folder")

    let width = 64
    let height = 48
    let encoder = try ReplayEncoder(url: url, width: width, height: height, fps: 30)
    // A wrong frame size is refused and leaves it going.
    do {
      try encoder.append(rgba: Data(count: 10))
      check(false, "a short frame")
    } catch {}
    // 45 frames of pure red (RGBA).
    var red = Data(count: width * height * 4)
    for i in stride(from: 0, to: red.count, by: 4) {
      red[i] = 255
      red[i + 3] = 255
    }
    for _ in 0..<45 { try encoder.append(rgba: red) }
    check(encoder.frames == 45, "45 frames in")
    var finished: Error?? = .none
    encoder.finish { finished = .some($0) }
    let end = Date().addingTimeInterval(20)
    while finished == nil, Date() < end {
      RunLoop.main.run(until: Date().addingTimeInterval(0.02))
    }
    check(finished != nil, "finished")
    if case .some(.some(let error)) = finished { check(false, "finish failed: \(error)") }

    let asset = AVURLAsset(url: url)
    let track = asset.tracks(withMediaType: .video).first
    check(track != nil, "a video track")
    if let track = track {
      check(track.naturalSize == CGSize(width: width, height: height), "its size \(track.naturalSize)")
      let seconds = CMTimeGetSeconds(asset.duration)
      check(abs(seconds - 1.5) < 0.05, "1.5 s long, not \(seconds)")
    }
    check(asset.tracks(withMediaType: .audio).isEmpty, "no sound: no audio track")
    check(asset.metadata.isEmpty, "no metadata: \(asset.metadata)")
    check(asset.commonMetadata.isEmpty, "no common metadata")

    // A frame reads back red (H.264 is lossy: near enough).
    let images = AVAssetImageGenerator(asset: asset)
    images.requestedTimeToleranceBefore = .zero
    images.requestedTimeToleranceAfter = .zero
    if let image = try? images.copyCGImage(at: CMTime(value: 10, timescale: 30), actualTime: nil) {
      var pixel = [UInt8](repeating: 0, count: 4)
      let context = CGContext(
        data: &pixel, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
      context.draw(image, in: CGRect(x: -32, y: -24, width: image.width, height: image.height))
      check(pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60, "red, not \(pixel)")
    } else {
      check(false, "a frame read back")
    }

    // No metadata boxes anywhere in the file: no udta, meta or ©-tags.
    let bytes = try Data(contentsOf: url)
    for name in ["udta", "meta", "\u{A9}too", "\u{A9}xyz", "\u{A9}mak", "\u{A9}mod"] {
      let tag = Data(name.unicodeScalars.map { UInt8(truncatingIfNeeded: $0.value) })
      check(bytes.range(of: tag) == nil, "no \(name) box")
    }

    // Cancel deletes the folder.
    let other = try ReplayEncoder.newFile()
    let cancelled = try ReplayEncoder(url: other, width: 32, height: 32, fps: 30)
    try cancelled.append(rgba: Data(count: 32 * 32 * 4))
    cancelled.cancel()
    check(
      !FileManager.default.fileExists(atPath: other.deletingLastPathComponent().path),
      "cancel deletes its folder")

    try checkSound(check)

    // REPLAY_KEEP=path keeps a copy (app/test/fixtures/replay.mp4 is one).
    if let keep = ProcessInfo.processInfo.environment["REPLAY_KEEP"] {
      try? FileManager.default.removeItem(atPath: keep)
      try FileManager.default.copyItem(at: url, to: URL(fileURLWithPath: keep))
    }
    try? FileManager.default.removeItem(at: folder)
    if failures == 0 {
      print("ReplayWriterCheck: all passed")
    } else {
      print("ReplayWriterCheck: \(failures) failed")
      exit(1)
    }
  }

  /// A tone, [seconds] long, at [amplitude], as a WAV file's bytes.
  static func tone(rate: Double, channels: UInt32, seconds: Double, amplitude: Float) throws -> Data {
    let url = FileManager.default.temporaryDirectory
      .appendingPathComponent("replay-check-\(UUID().uuidString).wav")
    defer { try? FileManager.default.removeItem(at: url) }
    let format = AVAudioFormat(standardFormatWithSampleRate: rate, channels: channels)!
    let frames = AVAudioFrameCount(rate * seconds)
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames)!
    buffer.frameLength = frames
    for c in 0..<Int(channels) {
      for k in 0..<Int(frames) {
        buffer.floatChannelData![c][k] = amplitude * sinf(2 * .pi * 1000 * Float(k) / Float(rate))
      }
    }
    do {
      let file = try AVAudioFile(
        forWriting: url,
        settings: [
          AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: rate,
          AVNumberOfChannelsKey: channels, AVLinearPCMBitDepthKey: 32,
          AVLinearPCMIsFloatKey: true,
        ])
      try file.write(from: buffer)
    }
    return try Data(contentsOf: url)
  }

  static func checkSound(_ report: (Bool, String, Int) -> Void) throws {
    func check(_ ok: Bool, _ what: String, line: Int = #line) { report(ok, what, line) }
    let stereo = try tone(rate: 48000, channels: 2, seconds: 0.2, amplitude: 0.5)
    let mono = try tone(rate: 44100, channels: 1, seconds: 0.2, amplitude: 0.5)

    // Refused: no files, a cue of no file, a bad gain, and bytes that aren't audio.
    typealias Cue = ReplayEncoder.Sound.Cue
    check((try? ReplayEncoder.Sound(files: [], cues: [])) == nil, "no files")
    check(
      (try? ReplayEncoder.Sound(files: [stereo], cues: [Cue(file: 1, at: 0, gain: 1)])) == nil,
      "a cue of no file")
    check(
      (try? ReplayEncoder.Sound(files: [stereo], cues: [Cue(file: 0, at: -1, gain: 1)])) == nil,
      "a cue before the start")
    check(
      (try? ReplayEncoder.Sound(files: [stereo], cues: [Cue(file: 0, at: 0, gain: .nan)])) == nil,
      "a gain that isn't a number")
    let noise = try ReplayEncoder.Sound(files: [Data(repeating: 7, count: 1000)], cues: [])
    check(
      (try? noise.mix(seconds: 1, folder: FileManager.default.temporaryDirectory)) == nil,
      "bytes that aren't audio")

    // 1.5 s: the tone at 0, the mono one at 0.5, the tone twice as loud
    // at 1.0 (a peak of 1.0, rounded off by the soft clip).
    let sound = try ReplayEncoder.Sound(
      files: [stereo, mono],
      cues: [
        Cue(file: 0, at: 0, gain: 1), Cue(file: 1, at: 0.5, gain: 1),
        Cue(file: 0, at: 1.0, gain: 2), Cue(file: 0, at: 1.45, gain: 1),
      ])
    let url = try ReplayEncoder.newFile()
    defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    let encoder = try ReplayEncoder(url: url, width: 64, height: 48, fps: 30)
    for _ in 0..<45 { try encoder.append(rgba: Data(count: 64 * 48 * 4)) }
    var finished: Error?? = .none
    encoder.finish(sound: sound) { finished = .some($0) }
    let end = Date().addingTimeInterval(20)
    while finished == nil, Date() < end {
      RunLoop.main.run(until: Date().addingTimeInterval(0.02))
    }
    check(finished != nil, "finished with sound")
    if case .some(.some(let error)) = finished { check(false, "finish with sound failed: \(error)") }
    let folder = try FileManager.default.contentsOfDirectory(
      atPath: url.deletingLastPathComponent().path)
    check(
      folder.contains("claktory-replay.mp4")
        && !folder.contains { $0 == "video.mp4" || $0.hasPrefix("sound-") },
      "the video, and none of what made it, in its folder: \(folder)")

    let asset = AVURLAsset(url: url)
    check(abs(CMTimeGetSeconds(asset.duration) - 1.5) < 0.05, "still 1.5 s: \(asset.duration)")
    check(asset.tracks(withMediaType: .video).count == 1, "the video track")
    let audio = asset.tracks(withMediaType: .audio)
    check(audio.count == 1, "an audio track")
    if let track = audio.first,
      let format = track.formatDescriptions.first.map({ $0 as! CMAudioFormatDescription }),
      let basic = CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee
    {
      check(basic.mFormatID == kAudioFormatMPEG4AAC, "AAC")
      check(basic.mSampleRate == 48000, "48 kHz, not \(basic.mSampleRate)")
      check(basic.mChannelsPerFrame == 2, "stereo")
      check(abs(CMTimeGetSeconds(track.timeRange.duration) - 1.5) < 0.06,
        "the sound as long as the video: \(track.timeRange.duration)")
    }
    check(asset.metadata.isEmpty, "no metadata with sound")
    let bytes = try Data(contentsOf: url)
    for name in ["udta", "meta"] {
      check(bytes.range(of: Data(name.utf8)) == nil, "no \(name) box with sound")
    }

    // Read back: loud where each cue is, quiet between.
    let file = try AVAudioFile(forReading: url)
    let read = AVAudioPCMBuffer(
      pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length))!
    try file.read(into: read)
    let rate = file.processingFormat.sampleRate
    func peak(_ from: Double, _ to: Double, channel: Int = 0) -> Float {
      let samples = read.floatChannelData![channel]
      let a = Int(from * rate)
      let b = min(Int(to * rate), Int(read.frameLength))
      return (a..<b).reduce(Float(0)) { max($0, abs(samples[$1])) }
    }
    check(peak(0.02, 0.18) > 0.4, "the tone at 0: \(peak(0.02, 0.18))")
    check(peak(0.3, 0.45) < 0.05, "quiet after it: \(peak(0.3, 0.45))")
    check(peak(0.52, 0.68, channel: 1) > 0.4, "the mono tone at 0.5, both sides: \(peak(0.52, 0.68, channel: 1))")
    check(peak(0.8, 0.95) < 0.05, "quiet after it: \(peak(0.8, 0.95))")
    let loud = peak(1.02, 1.18)
    check(loud > 0.85 && loud < 0.98, "twice as loud, rounded off below 1: \(loud)")
  }
}