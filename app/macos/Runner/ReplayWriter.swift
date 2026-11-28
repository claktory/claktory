// History's video export (app/lib/history/export.dart, #458 E1): encodes
// the frames the app renders, one at a time, into an MP4 with
// AVAssetWriter, on the Mac and the iPhone (the iPhone's Runner builds this
// same file).
//
// claktory/replay-writer:
// - "start" {width, height, fps}: a new MP4, made here, in a fresh folder
//   of the app's temporary folder's claktory-share (where
//   lib/share_files.dart keeps what's shared and sweeps it). Answers its
//   path. It takes no path, so it can't be pointed at other files. One at
//   a time: a new start cancels the one before.
// - "frame" {rgba: the frame's pixels, width × height × 4 bytes, RGBA}:
//   appended as the next frame, at 1/fps after the last. Answers once
//   it's in, so the app sends the next only then.
// - "finish" {sound?: {files: [audio files' bytes], cues: [[file, at,
//   gain]]}}: the file, complete. Answers its path. With sound, each cue
//   plays its file (an index into files) from `at` seconds at `gain`
//   (linear), summed and soft-clipped into an AAC track as long as the
//   video; without, the file has no audio track at all.
// - "cancel": stops and deletes it, folder and all.
// On an iPhone or iPad, where a finished video is saved (a Mac's app moves
// it into ~/Movies/Claktory itself):
// - "saveToPhotos" {path}: adds it to Photos (add-only access, asked for
//   the first time). Errors "denied" when Photos isn't allowed.
// - "saveToFiles" {path, name}: the Files sheet to export a copy, named
//   `name`. Answers true once saved, false if the person cancelled.
// Both take only a video made here (in claktory-share), never another file.
// Errors: "bad" (arguments), "limit" (too big or too long), "none" (no
// export started), "failed" (the encoder's).
//
// The file carries no metadata: no location, device or software, nothing
// AVAssetWriter adds of its own (Fugo); its header's dates are zeroed by
// the app when dates aren't shown.
import AVFoundation
import Accelerate

#if os(iOS)
  import Photos
  import UIKit
#endif

// Without Flutter (RunnerTests/ReplayWriterCheck.swift), the encoder alone.
#if canImport(FlutterMacOS)
  import FlutterMacOS
#elseif canImport(Flutter)
  import Flutter
#endif

/// The encoder alone, without Flutter, so it can be checked by itself.
final class ReplayEncoder {
  /// The largest frame side, and the most frames (a minute and a half at
  /// 60 fps): a bad caller can't fill the disk.
  static let maxSide = 1920
  static let maxFrames = 5400

  enum Failure: Error {
    case bad(String)
    case limit(String)
    case failed(String)
  }

  /// Where exports are made: a fresh folder in the share folder of the
  /// app's temporary folder, which lib/share_files.dart sweeps.
  static func newFile() throws -> URL {
    let folder = FileManager.default.temporaryDirectory
      .appendingPathComponent("claktory-share", isDirectory: true)
      .appendingPathComponent(UUID().uuidString, isDirectory: true)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    return folder.appendingPathComponent("claktory-replay.mp4")
  }

  let url: URL
  let width: Int
  let height: Int
  let fps: Int32
  private(set) var frames = 0
  private let writer: AVAssetWriter
  private let input: AVAssetWriterInput
  private let adaptor: AVAssetWriterInputPixelBufferAdaptor

  init(url: URL, width: Int, height: Int, fps: Int) throws {
    guard width >= 16, height >= 16, width % 2 == 0, height % 2 == 0 else {
      throw Failure.bad("width and height: even, 16 or more")
    }
    guard width <= Self.maxSide, height <= Self.maxSide else {
      throw Failure.limit("at most \(Self.maxSide) a side")
    }
    guard fps >= 1, fps <= 60 else { throw Failure.bad("fps: 1 to 60") }
    self.url = url
    self.width = width
    self.height = height
    self.fps = Int32(fps)
    do {
      writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
    } catch {
      throw Failure.failed(error.localizedDescription)
    }
    // Nothing about where or on what it was made.
    writer.metadata = []
    writer.shouldOptimizeForNetworkUse = true
    let bits = Double(width * height * fps) * 0.15
    input = AVAssetWriterInput(
      mediaType: .video,
      outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264,
        AVVideoWidthKey: width,
        AVVideoHeightKey: height,
        AVVideoColorPropertiesKey: [
          AVVideoColorPrimariesKey: AVVideoColorPrimaries_ITU_R_709_2,
          AVVideoTransferFunctionKey: AVVideoTransferFunction_ITU_R_709_2,
          AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2,
        ],
        AVVideoCompressionPropertiesKey: [
          AVVideoAverageBitRateKey: Int(bits),
          AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
          AVVideoMaxKeyFrameIntervalKey: fps * 2,
        ],
      ])
    input.expectsMediaDataInRealTime = false
    input.metadata = []
    adaptor = AVAssetWriterInputPixelBufferAdaptor(
      assetWriterInput: input,
      sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        kCVPixelBufferWidthKey as String: width,
        kCVPixelBufferHeightKey as String: height,
      ])
    guard writer.canAdd(input) else { throw Failure.failed("can't add the video") }
    writer.add(input)
    guard writer.startWriting() else {
      throw Failure.failed(writer.error?.localizedDescription ?? "can't start")
    }
    writer.startSession(atSourceTime: .zero)
  }

  /// Appends [rgba] (width × height × 4 bytes) as the next frame, waiting
  /// for the encoder to take it. Called on one queue, never the main one.
  func append(rgba: Data) throws {
    guard rgba.count == width * height * 4 else {
      throw Failure.bad("a frame is \(width * height * 4) bytes")
    }
    guard frames < Self.maxFrames else {
      throw Failure.limit("at most \(Self.maxFrames) frames")
    }
    // The encoder takes frames as fast as it can; up to 10 s for one.
    var waited = 0
    while !input.isReadyForMoreMediaData {
      if writer.status != .writing || waited > 5000 {
        throw Failure.failed(writer.error?.localizedDescription ?? "the encoder stopped")
      }
      usleep(2000)
      waited += 1
    }
    guard let pool = adaptor.pixelBufferPool else {
      throw Failure.failed("no pixel buffers")
    }
    var made: CVPixelBuffer?
    guard CVPixelBufferPoolCreatePixelBuffer(nil, pool, &made) == kCVReturnSuccess,
      let buffer = made
    else { throw Failure.failed("no pixel buffer") }
    CVPixelBufferLockBaseAddress(buffer, [])
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    guard let base = CVPixelBufferGetBaseAddress(buffer) else {
      throw Failure.failed("no pixel buffer memory")
    }
    let error: vImage_Error = rgba.withUnsafeBytes { raw in
      var source = vImage_Buffer(
        data: UnsafeMutableRawPointer(mutating: raw.baseAddress!),
        height: vImagePixelCount(height), width: vImagePixelCount(width),
        rowBytes: width * 4)
      var target = vImage_Buffer(
        data: base, height: vImagePixelCount(height), width: vImagePixelCount(width),
        rowBytes: CVPixelBufferGetBytesPerRow(buffer))
      // RGBA to BGRA.
      let map: [UInt8] = [2, 1, 0, 3]
      return vImagePermuteChannels_ARGB8888(&source, &target, map, vImage_Flags(kvImageNoFlags))
    }
    guard error == kvImageNoError else { throw Failure.failed("vImage \(error)") }
    // Tagged as the output is, so the conversion to YUV doesn't guess and
    // wash the colours out (Gelato).
    CVBufferSetAttachment(
      buffer, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2,
      .shouldPropagate)
    CVBufferSetAttachment(
      buffer, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2,
      .shouldPropagate)
    CVBufferSetAttachment(
      buffer, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
      .shouldPropagate)
    let at = CMTime(value: CMTimeValue(frames), timescale: fps)
    guard adaptor.append(buffer, withPresentationTime: at) else {
      throw Failure.failed(writer.error?.localizedDescription ?? "a frame wasn't taken")
    }
    frames += 1
  }

  /// Ends the file, with [sound] mixed into its audio track when given;
  /// [done] gets nil once it's complete.
  func finish(sound: Sound? = nil, _ done: @escaping (Error?) -> Void) {
    guard frames > 0 else {
      cancel()
      done(Failure.bad("no frames"))
      return
    }
    input.markAsFinished()
    let duration = CMTime(value: CMTimeValue(frames), timescale: fps)
    writer.endSession(atSourceTime: duration)
    writer.finishWriting { [writer, url] in
      guard writer.status == .completed else {
        done(Failure.failed(writer.error?.localizedDescription ?? "couldn't finish"))
        return
      }
      guard let sound = sound else {
        done(nil)
        return
      }
      // The video alone beside it, then both into the file itself.
      let silent = url.deletingLastPathComponent().appendingPathComponent("video.mp4")
      do {
        try FileManager.default.moveItem(at: url, to: silent)
        let samples = try sound.mix(
          seconds: CMTimeGetSeconds(duration), folder: url.deletingLastPathComponent())
        Self.mux(video: silent, audio: samples, duration: duration, into: url) { error in
          try? FileManager.default.removeItem(at: silent)
          done(error)
        }
      } catch {
        done(error)
      }
    }
  }

  /// A soundtrack: audio files (anything AVAudioFile reads), and when and
  /// how loud each plays.
  struct Sound {
    static let rate = 48000.0
    static let maxFiles = 16
    static let maxFileBytes = 16 << 20
    static let maxCues = 10000

    struct Cue {
      let file: Int
      let at: Double
      let gain: Float
    }

    let files: [Data]
    let cues: [Cue]

    init(files: [Data], cues: [Cue]) throws {
      guard !files.isEmpty, files.count <= Self.maxFiles,
        files.allSatisfy({ !$0.isEmpty && $0.count <= Self.maxFileBytes })
      else { throw Failure.bad("sound: 1 to \(Self.maxFiles) files of 16 MB at most") }
      guard cues.count <= Self.maxCues,
        cues.allSatisfy({
          files.indices.contains($0.file) && $0.at.isFinite && $0.at >= 0
            && $0.gain.isFinite && $0.gain >= 0 && $0.gain <= 4
        })
      else { throw Failure.bad("sound: cues of a file, a time and a gain") }
      self.files = files
      self.cues = cues
    }

    /// The mix, [seconds] long at 48 kHz, stereo and interleaved: every cue
    /// added in, then soft-clipped so a loud moment rounds off instead of
    /// cracking. The files are decoded from copies in [folder].
    func mix(seconds: Double, folder: URL) throws -> [Float] {
      let length = Int((seconds * Self.rate).rounded())
      var bus = [Float](repeating: 0, count: length * 2)
      let decoded = try files.enumerated().map { index, data in
        try Self.decode(data, at: folder.appendingPathComponent("sound-\(index)"))
      }
      for cue in cues {
        let start = Int((cue.at * Self.rate).rounded())
        let (left, right) = decoded[cue.file]
        let count = min(length - start, left.count)
        guard count > 0 else { continue }
        var gain = cue.gain
        bus.withUnsafeMutableBufferPointer { out in
          let at = out.baseAddress! + start * 2
          vDSP_vsma(left, 1, &gain, at, 2, at, 2, vDSP_Length(count))
          vDSP_vsma(right, 1, &gain, at + 1, 2, at + 1, 2, vDSP_Length(count))
        }
      }
      for k in bus.indices {
        let x = bus[k]
        let a = abs(x)
        if a >= 0.7 { bus[k] = (x < 0 ? -1 : 1) * (0.7 + 0.3 * tanh((a - 0.7) / 0.3)) }
      }
      return bus
    }

    /// [data] as 48 kHz stereo samples, converted when it's anything else.
    static func decode(_ data: Data, at url: URL) throws -> ([Float], [Float]) {
      try data.write(to: url)
      defer { try? FileManager.default.removeItem(at: url) }
      let file: AVAudioFile
      do {
        file = try AVAudioFile(forReading: url)
      } catch {
        throw Failure.bad("sound: a file that isn't audio")
      }
      guard file.length > 0, Double(file.length) <= file.processingFormat.sampleRate * 600,
        let read = AVAudioPCMBuffer(
          pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length))
      else { throw Failure.bad("sound: a file 10 minutes long at most") }
      do {
        try file.read(into: read)
      } catch {
        throw Failure.failed("sound: \(error.localizedDescription)")
      }
      let target = AVAudioFormat(standardFormatWithSampleRate: rate, channels: 2)!
      var buffer = read
      if read.format != target {
        guard let converter = AVAudioConverter(from: read.format, to: target),
          let out = AVAudioPCMBuffer(
            pcmFormat: target,
            frameCapacity: AVAudioFrameCount(
              Double(read.frameLength) * rate / read.format.sampleRate) + 4096)
        else { throw Failure.failed("sound: can't convert a file") }
        var given = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
          if given {
            status.pointee = .endOfStream
            return nil
          }
          given = true
          status.pointee = .haveData
          return read
        }
        if let error = error { throw Failure.failed("sound: \(error.localizedDescription)") }
        buffer = out
      }
      let count = Int(buffer.frameLength)
      guard let channels = buffer.floatChannelData else {
        throw Failure.failed("sound: no samples")
      }
      return (
        Array(UnsafeBufferPointer(start: channels[0], count: count)),
        Array(UnsafeBufferPointer(start: channels[1], count: count))
      )
    }
  }

  /// [video]'s frames as they are, with [audio] (48 kHz stereo,
  /// interleaved) encoded as AAC beside them, into [url], [duration] long.
  static func mux(
    video: URL, audio: [Float], duration: CMTime, into url: URL,
    _ done: @escaping (Error?) -> Void
  ) {
    let asset = AVURLAsset(url: video)
    guard let track = asset.tracks(withMediaType: .video).first,
      let hint = track.formatDescriptions.first
    else {
      done(Failure.failed("no video to add the sound to"))
      return
    }
    let reader: AVAssetReader
    let writer: AVAssetWriter
    do {
      reader = try AVAssetReader(asset: asset)
      writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
    } catch {
      done(Failure.failed(error.localizedDescription))
      return
    }
    let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
    output.alwaysCopiesSampleData = false
    reader.add(output)
    writer.metadata = []
    writer.shouldOptimizeForNetworkUse = true
    let pictures = AVAssetWriterInput(
      mediaType: .video, outputSettings: nil, sourceFormatHint: (hint as! CMFormatDescription))
    pictures.expectsMediaDataInRealTime = false
    pictures.metadata = []
    let sound = AVAssetWriterInput(
      mediaType: .audio,
      outputSettings: [
        AVFormatIDKey: kAudioFormatMPEG4AAC,
        AVSampleRateKey: Sound.rate,
        AVNumberOfChannelsKey: 2,
        AVEncoderBitRateKey: 192_000,
      ])
    sound.expectsMediaDataInRealTime = false
    sound.metadata = []
    var description = AudioStreamBasicDescription(
      mSampleRate: Sound.rate, mFormatID: kAudioFormatLinearPCM,
      mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
      mBytesPerPacket: 8, mFramesPerPacket: 1, mBytesPerFrame: 8, mChannelsPerFrame: 2,
      mBitsPerChannel: 32, mReserved: 0)
    var made: CMAudioFormatDescription?
    CMAudioFormatDescriptionCreate(
      allocator: nil, asbd: &description, layoutSize: 0, layout: nil, magicCookieSize: 0,
      magicCookie: nil, extensions: nil, formatDescriptionOut: &made)
    guard let format = made, writer.canAdd(pictures), writer.canAdd(sound) else {
      done(Failure.failed("can't add the sound"))
      return
    }
    writer.add(pictures)
    writer.add(sound)
    guard reader.startReading(), writer.startWriting() else {
      done(
        Failure.failed(
          reader.error?.localizedDescription ?? writer.error?.localizedDescription
            ?? "can't start"))
      return
    }
    writer.startSession(atSourceTime: .zero)

    // Each input takes what it can whenever it's ready, so the two stay
    // interleaved as the file wants them.
    let group = DispatchGroup()
    var picturesFailed: String?
    var soundFailed: String?
    group.enter()
    var picturesDone = false
    pictures.requestMediaDataWhenReady(on: DispatchQueue(label: "claktory.replay-pictures")) {
      while !picturesDone, pictures.isReadyForMoreMediaData {
        if let sample = output.copyNextSampleBuffer() {
          if pictures.append(sample) { continue }
          picturesFailed = writer.error?.localizedDescription ?? "a frame wasn't taken"
        } else if reader.status == .failed {
          picturesFailed = reader.error?.localizedDescription ?? "the video couldn't be read"
        }
        picturesDone = true
        pictures.markAsFinished()
        group.leave()
      }
    }
    group.enter()
    let frames = audio.count / 2
    var next = 0
    var soundDone = false
    sound.requestMediaDataWhenReady(on: DispatchQueue(label: "claktory.replay-sound")) {
      while !soundDone, sound.isReadyForMoreMediaData {
        let count = min(4800, frames - next)
        if count > 0 {
          if let sample = Self.samples(audio, from: next, count: count, format: format),
            sound.append(sample)
          {
            next += count
            continue
          }
          soundFailed = writer.error?.localizedDescription ?? "the sound wasn't taken"
        }
        soundDone = true
        sound.markAsFinished()
        group.leave()
      }
    }
    group.notify(queue: DispatchQueue.global()) {
      if let failed = picturesFailed ?? soundFailed {
        reader.cancelReading()
        writer.cancelWriting()
        done(Failure.failed(failed))
        return
      }
      writer.endSession(atSourceTime: duration)
      writer.finishWriting {
        if writer.status == .completed {
          done(nil)
        } else {
          done(Failure.failed(writer.error?.localizedDescription ?? "couldn't finish"))
        }
      }
    }
  }

  /// [count] frames of [audio] from [from], as a sample buffer to append.
  private static func samples(
    _ audio: [Float], from: Int, count: Int, format: CMAudioFormatDescription
  ) -> CMSampleBuffer? {
    let bytes = count * 8
    var block: CMBlockBuffer?
    guard
      CMBlockBufferCreateWithMemoryBlock(
        allocator: nil, memoryBlock: nil, blockLength: bytes, blockAllocator: nil,
        customBlockSource: nil, offsetToData: 0, dataLength: bytes,
        flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block) == noErr,
      let block = block
    else { return nil }
    let copied = audio.withUnsafeBytes { raw in
      CMBlockBufferReplaceDataBytes(
        with: raw.baseAddress! + from * 8, blockBuffer: block, offsetIntoDestination: 0,
        dataLength: bytes)
    }
    guard copied == noErr else { return nil }
    var sample: CMSampleBuffer?
    guard
      CMAudioSampleBufferCreateReadyWithPacketDescriptions(
        allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: count,
        presentationTimeStamp: CMTime(value: CMTimeValue(from), timescale: CMTimeScale(Sound.rate)),
        packetDescriptions: nil, sampleBufferOut: &sample) == noErr
    else { return nil }
    return sample
  }

  /// Stops, and deletes what was written, its folder too.
  func cancel() {
    if writer.status == .writing { writer.cancelWriting() }
    try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
  }
}

#if canImport(FlutterMacOS) || canImport(Flutter)
final class ReplayWriter {
  /// Kept for the app's lifetime, once registered.
  private static var shared: ReplayWriter?

  static func register(with messenger: FlutterBinaryMessenger) {
    shared = ReplayWriter(messenger: messenger)
  }

  private let channel: FlutterMethodChannel
  private let queue = DispatchQueue(label: "claktory.replay-writer")

  /// The export under way; touched only on [queue].
  private var encoder: ReplayEncoder?

  init(messenger: FlutterBinaryMessenger) {
    channel = FlutterMethodChannel(name: "claktory/replay-writer", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, result in
      self?.handle(call, result)
    }
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    let arguments = call.arguments as? [String: Any]
    // Answers on the main thread, as Flutter wants.
    let reply: (Any?) -> Void = { value in DispatchQueue.main.async { result(value) } }
    switch call.method {
    case "start":
      guard let width = arguments?["width"] as? Int,
        let height = arguments?["height"] as? Int,
        let fps = arguments?["fps"] as? Int
      else {
        result(FlutterError(code: "bad", message: "width, height and fps", details: nil))
        return
      }
      queue.async {
        self.encoder?.cancel()
        self.encoder = nil
        do {
          let url = try ReplayEncoder.newFile()
          do {
            self.encoder = try ReplayEncoder(url: url, width: width, height: height, fps: fps)
          } catch {
            try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
            throw error
          }
          reply(url.path)
        } catch {
          reply(Self.flutterError(error))
        }
      }
    case "frame":
      guard let bytes = arguments?["rgba"] as? FlutterStandardTypedData else {
        result(FlutterError(code: "bad", message: "rgba", details: nil))
        return
      }
      queue.async {
        guard let encoder = self.encoder else {
          reply(FlutterError(code: "none", message: "no export started", details: nil))
          return
        }
        do {
          try encoder.append(rgba: bytes.data)
          reply(nil)
        } catch {
          // A frame that fails ends it: nothing half made stays.
          encoder.cancel()
          self.encoder = nil
          reply(Self.flutterError(error))
        }
      }
    case "finish":
      let sound: ReplayEncoder.Sound?
      do {
        sound = try Self.sound(arguments?["sound"])
      } catch {
        result(Self.flutterError(error))
        return
      }
      queue.async {
        guard let encoder = self.encoder else {
          reply(FlutterError(code: "none", message: "no export started", details: nil))
          return
        }
        self.encoder = nil
        encoder.finish(sound: sound) { error in
          if let error = error {
            encoder.cancel()
            reply(Self.flutterError(error))
          } else {
            reply(encoder.url.path)
          }
        }
      }
    case "cancel":
      queue.async {
        self.encoder?.cancel()
        self.encoder = nil
        reply(nil)
      }
    #if os(iOS)
      case "saveToPhotos":
        guard let url = Self.madeHere(arguments?["path"]) else {
          result(FlutterError(code: "bad", message: "a video made here", details: nil))
          return
        }
        Self.saveToPhotos(url, reply)
      case "saveToFiles":
        guard let url = Self.madeHere(arguments?["path"]),
          let name = arguments?["name"] as? String,
          Self.plainName(name)
        else {
          result(FlutterError(code: "bad", message: "a video made here, and a name", details: nil))
          return
        }
        SaveToFiles.show(url, named: name, result)
    #endif
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  #if os(iOS)
    /// [path] when it's a video this writer made: an MP4 in a folder of
    /// claktory-share, nowhere else.
    private static func madeHere(_ path: Any?) -> URL? {
      guard let path = path as? String else { return nil }
      let shares = FileManager.default.temporaryDirectory
        .appendingPathComponent("claktory-share", isDirectory: true)
        .resolvingSymlinksInPath().standardizedFileURL.pathComponents
      let url = URL(fileURLWithPath: path).resolvingSymlinksInPath().standardizedFileURL
      let parts = url.pathComponents
      guard parts.count == shares.count + 2,
        Array(parts.prefix(shares.count)) == shares,
        url.pathExtension == "mp4",
        FileManager.default.fileExists(atPath: url.path)
      else { return nil }
      return url
    }

    /// A file name without folders in it.
    private static func plainName(_ name: String) -> Bool {
      !name.isEmpty && name.count <= 200 && !name.contains("/") && !name.hasPrefix(".")
    }

    private static func saveToPhotos(_ url: URL, _ reply: @escaping (Any?) -> Void) {
      PHPhotoLibrary.requestAuthorization(for: .addOnly) { status in
        guard status == .authorized || status == .limited else {
          reply(FlutterError(code: "denied", message: "Photos isn't allowed", details: nil))
          return
        }
        PHPhotoLibrary.shared().performChanges({
          let options = PHAssetResourceCreationOptions()
          options.originalFilename = url.lastPathComponent
          PHAssetCreationRequest.forAsset().addResource(with: .video, fileURL: url, options: options)
        }) { saved, error in
          if saved {
            reply(nil)
          } else {
            reply(
              FlutterError(
                code: "failed", message: error?.localizedDescription ?? "not saved", details: nil))
          }
        }
      }
    }
  #endif

  /// "finish"'s sound: none when it isn't given.
  private static func sound(_ given: Any?) throws -> ReplayEncoder.Sound? {
    guard let given = given, !(given is NSNull) else { return nil }
    guard let sound = given as? [String: Any],
      let files = sound["files"] as? [FlutterStandardTypedData],
      let cues = sound["cues"] as? [[Any]]
    else { throw ReplayEncoder.Failure.bad("sound: files and cues") }
    return try ReplayEncoder.Sound(
      files: files.map { $0.data },
      cues: try cues.map { cue in
        guard cue.count == 3, let file = cue[0] as? Int,
          let at = (cue[1] as? NSNumber)?.doubleValue,
          let gain = (cue[2] as? NSNumber)?.floatValue
        else { throw ReplayEncoder.Failure.bad("sound: a cue is [file, at, gain]") }
        return ReplayEncoder.Sound.Cue(file: file, at: at, gain: gain)
      })
  }

  private static func flutterError(_ error: Error) -> FlutterError {
    switch error {
    case ReplayEncoder.Failure.bad(let why):
      return FlutterError(code: "bad", message: why, details: nil)
    case ReplayEncoder.Failure.limit(let why):
      return FlutterError(code: "limit", message: why, details: nil)
    case ReplayEncoder.Failure.failed(let why):
      return FlutterError(code: "failed", message: why, details: nil)
    default:
      return FlutterError(code: "failed", message: error.localizedDescription, details: nil)
    }
  }
}
#endif

#if os(iOS) && canImport(Flutter)
  /// The Files sheet exporting a copy of a file (a video, the recovery
  /// key), under the name the app gives it. Answers true once it's saved,
  /// false if cancelled.
  final class SaveToFiles: NSObject, UIDocumentPickerDelegate {
    /// The sheet showing now, kept until it answers.
    private static var current: SaveToFiles?
    private var result: FlutterResult?
    private var copy: URL?

    static func show(_ url: URL, named name: String, _ result: @escaping FlutterResult) {
      let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
      let scene = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
      guard let window = scene?.keyWindow ?? scene?.windows.first,
        var top = window.rootViewController
      else {
        result(
          FlutterError(code: "unavailable", message: "Claktory's window isn't open", details: nil))
        return
      }
      while let shown = top.presentedViewController { top = shown }
      // A copy under its name, beside it: the sheet names what it saves
      // after the file.
      let named = url.deletingLastPathComponent().appendingPathComponent(name)
      do {
        if named != url {
          try? FileManager.default.removeItem(at: named)
          try FileManager.default.linkItem(at: url, to: named)
        }
      } catch {
        result(FlutterError(code: "failed", message: error.localizedDescription, details: nil))
        return
      }
      current?.answer(false)
      let save = SaveToFiles()
      save.result = result
      save.copy = named == url ? nil : named
      current = save
      let picker = UIDocumentPickerViewController(forExporting: [named], asCopy: true)
      picker.delegate = save
      top.present(picker, animated: true)
    }

    private func answer(_ saved: Bool) {
      if let copy = copy { try? FileManager.default.removeItem(at: copy) }
      copy = nil
      result?(saved)
      result = nil
      if Self.current === self { Self.current = nil }
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
      answer(!urls.isEmpty)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
      answer(false)
    }
  }
#endif
