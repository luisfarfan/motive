/* On-device speech recognition for live captions (macOS 26 SpeechAnalyzer).
 *
 * SpeechAnalyzer runs Apple's models on this Mac and has no server mode. The
 * older SFSpeechRecognizer, which can use Apple's servers, is never used here.
 * A language without an installed model is an error, never a reason to fall
 * back to anything else, and nothing is downloaded unless `install` is called.
 *
 * C boundary only: Rust owns the session, feeds mono 48 kHz floats from its own
 * thread and gets events on arbitrary threads. No audio is stored or logged.
 */
import AVFoundation
import Foundation
import Speech

typealias SpeechEvent = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>?) -> Void

// Kept in step with `Event::from_native` in src/captions/recognizer.rs.
private enum Kind: Int32 {
    case ready = 1, result, failed, flushed, closed, languages, installed
}
/// Serialises events and drops anything after `closed`, when the Rust side frees
/// its context: a late `flush` must not reach it.
private final class Listener: @unchecked Sendable {
    private let event: SpeechEvent
    private let context: UnsafeMutableRawPointer?
    private let lock = NSLock()
    private var done = false
    init(event: @escaping SpeechEvent, context: UnsafeMutableRawPointer?) { (self.event, self.context) = (event, context) }
    func send(_ kind: Kind, _ text: String) {
        lock.withLock {
            guard !done else { return }
            done = kind == .closed
            text.withCString { event(context, kind.rawValue, $0) }
        }
    }
    func send(_ kind: Kind, json: Any) {
        guard let data = try? JSONSerialization.data(withJSONObject: json) else { return }
        send(kind, String(decoding: data, as: UTF8.self))
    }
}

@available(macOS 26.0, *)
private enum Engine {
    case speech(SpeechTranscriber)
    case dictation(DictationTranscriber)

    var name: String {
        switch self {
        case .speech: "speech_transcriber"
        case .dictation: "dictation_transcriber"
        }
    }
    var module: any SpeechModule {
        switch self {
        case .speech(let module): module
        case .dictation(let module): module
        }
    }
    static func speech(_ locale: Locale) -> Engine {
        .speech(SpeechTranscriber(locale: locale, transcriptionOptions: [],
            reportingOptions: [.volatileResults, .fastResults], attributeOptions: [.audioTimeRange]))
    }
    static func dictation(_ locale: Locale) -> Engine {
        .dictation(DictationTranscriber(locale: locale, contentHints: [], transcriptionOptions: [.punctuation],
            reportingOptions: [.volatileResults, .frequentFinalization], attributeOptions: [.audioTimeRange]))
    }
    static func has(_ locales: [Locale], _ wanted: Locale) -> Bool {
        locales.contains { $0.identifier(.bcp47) == wanted.identifier(.bcp47) }
    }
    /// The better model when both are on disk; nil when neither is.
    static func installed(_ locale: Locale) async -> Engine? {
        if SpeechTranscriber.isAvailable, has(await SpeechTranscriber.installedLocales, locale) { return speech(locale) }
        if has(await DictationTranscriber.installedLocales, locale) { return dictation(locale) }
        return nil
    }
    static func supported(_ locale: Locale) async -> Engine? {
        if SpeechTranscriber.isAvailable, has(await SpeechTranscriber.supportedLocales, locale) { return speech(locale) }
        if has(await DictationTranscriber.supportedLocales, locale) { return dictation(locale) }
        return nil
    }
}

private func seconds(_ time: CMTime) -> Double { time.seconds.isFinite ? time.seconds : 0 }

/// Words with their times, in seconds of audio fed to this session.
@available(macOS 26.0, *)
private func payload(_ text: AttributedString, _ range: CMTimeRange, final: Bool) -> [String: Any] {
    var words: [[Any]] = []
    for run in text.runs {
        let time = run.audioTimeRange ?? range
        words.append([String(text[run.range].characters), seconds(time.start), seconds(time.end)])
    }
    return ["final": final, "start": seconds(range.start), "end": seconds(range.end), "words": words]
}

/// `notReady` audio is not part of the session, so its clock must not count it.
private enum Fed: Int32 { case notReady = 0, taken, behind }

private protocol Session: AnyObject {
    func feed(_ samples: UnsafePointer<Float>, _ count: Int) -> Fed
    func flush()
    func close()
}

@available(macOS 26.0, *)
private final class AnalyzerSession: Session, @unchecked Sendable {
    /// About a minute of 40 ms blocks: beyond that the Mac is not keeping up.
    private static let backlog = 1500
    private let listener: Listener
    private let lock = NSLock()
    private var continuation: AsyncStream<AnalyzerInput>.Continuation?
    private var converter: AVAudioConverter?
    private var analyzer: SpeechAnalyzer?
    private let source = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48000, channels: 1, interleaved: false)!
    private var closing = false

    init(_ locale: Locale, _ listener: Listener) {
        self.listener = listener
        Task(priority: .userInitiated) { await self.run(locale) }
    }
    private func run(_ locale: Locale) async {
        defer { listener.send(.closed, "") }
        guard let engine = await Engine.installed(locale) else {
            let known = await Engine.supported(locale) != nil
            listener.send(.failed, known ? "CAPTIONS_MODEL_MISSING" : "CAPTIONS_LANGUAGE_UNSUPPORTED")
            return
        }
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [engine.module], considering: source),
              let converter = AVAudioConverter(from: source, to: format) else {
            listener.send(.failed, "CAPTIONS_AUDIO_FORMAT")
            return
        }
        converter.primeMethod = .none
        let (stream, continuation) = AsyncStream.makeStream(of: AnalyzerInput.self, bufferingPolicy: .bufferingOldest(Self.backlog))
        let analyzer = SpeechAnalyzer(modules: [engine.module], options: .init(priority: .userInitiated, modelRetention: .whileInUse))
        do {
            try await analyzer.prepareToAnalyze(in: format)
            let accepted = lock.withLock {
                guard !closing else { return false }
                (self.converter, self.continuation, self.analyzer) = (converter, continuation, analyzer)
                return true
            }
            guard accepted else { await analyzer.cancelAndFinishNow(); return }
            try await analyzer.start(inputSequence: stream)
            listener.send(.ready, engine.name)
            switch engine {
            case .speech(let module):
                for try await result in module.results {
                    listener.send(.result, json: payload(result.text, result.range, final: result.isFinal))
                }
            case .dictation(let module):
                for try await result in module.results {
                    listener.send(.result, json: payload(result.text, result.range, final: result.isFinal))
                }
            }
        } catch {
            if !lock.withLock({ closing }) { listener.send(.failed, "CAPTIONS_RECOGNITION_FAILED") }
            await analyzer.cancelAndFinishNow()
        }
        lock.withLock { (self.converter, self.continuation, self.analyzer) = (nil, nil, nil) }
    }
    func feed(_ samples: UnsafePointer<Float>, _ count: Int) -> Fed {
        let (converter, continuation) = lock.withLock { (self.converter, self.continuation) }
        guard let converter, let continuation else { return .notReady }
        guard count > 0,
              let input = AVAudioPCMBuffer(pcmFormat: source, frameCapacity: AVAudioFrameCount(count)),
              let output = AVAudioPCMBuffer(pcmFormat: converter.outputFormat,
                  frameCapacity: AVAudioFrameCount(Double(count) * converter.outputFormat.sampleRate / 48000) + 64)
        else { return .taken }
        input.frameLength = AVAudioFrameCount(count)
        input.floatChannelData![0].update(from: samples, count: count)
        var given = false
        converter.convert(to: output, error: nil) { _, status in
            if given { status.pointee = .noDataNow; return nil }
            given = true
            status.pointee = .haveData
            return input
        }
        guard output.frameLength > 0 else { return .taken }
        if case .dropped = continuation.yield(AnalyzerInput(buffer: output)) { return .behind }
        return .taken
    }
    /// Settles everything heard so far without ending the session.
    func flush() {
        let analyzer = lock.withLock { self.analyzer }
        Task(priority: .userInitiated) {
            try? await analyzer?.finalize(through: nil)
            self.listener.send(.flushed, "")
        }
    }
    func close() {
        let (analyzer, continuation) = lock.withLock {
            closing = true
            return (self.analyzer, self.continuation)
        }
        continuation?.finish()
        if let analyzer { Task { await analyzer.cancelAndFinishNow() } }
    }
}

/// macOS 15 has no on-device-only analyzer, so the feature stays off there.
private final class UnavailableSession: Session {
    init(_ listener: Listener) {
        listener.send(.failed, "CAPTIONS_NEED_MACOS_26")
        listener.send(.closed, "")
    }
    func feed(_ samples: UnsafePointer<Float>, _ count: Int) -> Fed { .notReady }
    func flush() {}
    func close() {}
}
private final class Box { let session: Session; init(_ session: Session) { self.session = session } }

/// `closed` is always the last event of a session; the context may be freed then.
@_cdecl("motive_speech_open")
func motiveSpeechOpen(_ locale: UnsafePointer<CChar>, _ event: @escaping SpeechEvent, _ context: UnsafeMutableRawPointer?) -> UnsafeMutableRawPointer {
    let listener = Listener(event: event, context: context)
    let session: Session
    if #available(macOS 26.0, *) { session = AnalyzerSession(Locale(identifier: String(cString: locale)), listener) }
    else { session = UnavailableSession(listener) }
    return Unmanaged.passRetained(Box(session)).toOpaque()
}
@_cdecl("motive_speech_feed")
func motiveSpeechFeed(_ handle: UnsafeMutableRawPointer, _ samples: UnsafePointer<Float>, _ count: Int) -> Int32 {
    Unmanaged<Box>.fromOpaque(handle).takeUnretainedValue().session.feed(samples, count).rawValue
}
@_cdecl("motive_speech_flush")
func motiveSpeechFlush(_ handle: UnsafeMutableRawPointer) {
    Unmanaged<Box>.fromOpaque(handle).takeUnretainedValue().session.flush()
}
@_cdecl("motive_speech_close")
func motiveSpeechClose(_ handle: UnsafeMutableRawPointer) {
    Unmanaged<Box>.fromOpaque(handle).takeRetainedValue().session.close()
}

/// Reads which models are on disk. It never downloads one.
@_cdecl("motive_speech_languages")
func motiveSpeechLanguages(_ locales: UnsafePointer<CChar>, _ event: @escaping SpeechEvent, _ context: UnsafeMutableRawPointer?) {
    let listener = Listener(event: event, context: context)
    let wanted = String(cString: locales).split(separator: ",").map(String.init)
    Task {
        var states: [String: String] = [:]
        for id in wanted {
            states[id] = "unsupported"
            if #available(macOS 26.0, *) {
                let locale = Locale(identifier: id)
                if let engine = await Engine.installed(locale) { states[id] = engine.name }
                else if await Engine.supported(locale) != nil { states[id] = "not_installed" }
            }
        }
        listener.send(.languages, json: states)
        listener.send(.closed, "")
    }
}
/// Asks macOS to download one language model from Apple. Only on request.
@_cdecl("motive_speech_install")
func motiveSpeechInstall(_ locale: UnsafePointer<CChar>, _ event: @escaping SpeechEvent, _ context: UnsafeMutableRawPointer?) {
    let listener = Listener(event: event, context: context)
    let id = String(cString: locale)
    Task {
        var code = "CAPTIONS_NEED_MACOS_26"
        if #available(macOS 26.0, *) {
            code = "CAPTIONS_LANGUAGE_UNSUPPORTED"
            if let engine = await Engine.supported(Locale(identifier: id)) {
                do {
                    try await AssetInventory.assetInstallationRequest(supporting: [engine.module])?.downloadAndInstall()
                    code = await Engine.installed(Locale(identifier: id)) == nil ? "CAPTIONS_INSTALL_FAILED" : ""
                } catch { code = "CAPTIONS_INSTALL_FAILED" }
            }
        }
        listener.send(.installed, code)
        listener.send(.closed, "")
    }
}
