import CoreGraphics
import CoreText
import Foundation
import ImageIO
import Vision

// Reads the text off snapshot images with Apple's on-device recogniser (Vision).
// Nothing leaves the Mac and no permission is needed: it only opens the image
// files the host names. One absolute image path per stdin line; one JSON line
// per image on stderr, like the other helpers:
//   {"type":"ready"}
//   {"type":"result","path":"…","width":1920,"height":1080,"lines":[{"text":"…","confidence":0.98,"x":0.1,"y":0.2,"w":0.5,"h":0.04}]}
//   {"type":"error","path":"…","code":"unreadable|ocr_failed","message":"…"}
// Boxes are normalised to 0...1 with the origin at the top left. Closing stdin
// stops the helper. `--selftest` draws a line of text, reads it back and exits
// 0 when the recogniser returned it.

let emitQueue = DispatchQueue(label: "com.mihirshilpi.meetingstracker.frame-ocr.emit")

func emit(event: [String: Any]) {
    guard JSONSerialization.isValidJSONObject(event),
          let data = try? JSONSerialization.data(withJSONObject: event)
    else { return }
    emitQueue.sync {
        FileHandle.standardError.write(data)
        FileHandle.standardError.write(Data([0x0a]))
    }
}

struct Options {
    var fast = false
    var languages: [String] = []
    var minTextHeight: Float = 0
}

func parseOptions() -> Options {
    var options = Options()
    let args = Array(CommandLine.arguments.dropFirst())
    var index = 0
    while index < args.count {
        switch args[index] {
        case "--fast":
            options.fast = true
        case "--languages":
            index += 1
            if index < args.count {
                options.languages = args[index].split(separator: ",").map(String.init)
            }
        case "--min-text-height":
            index += 1
            if index < args.count, let value = Float(args[index]) {
                options.minTextHeight = min(0.5, max(0, value))
            }
        default:
            break
        }
        index += 1
    }
    return options
}

func loadImage(path: String) -> CGImage? {
    let url = URL(fileURLWithPath: path) as CFURL
    guard let source = CGImageSourceCreateWithURL(url, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(source, 0, nil)
}

func recognise(image: CGImage, options: Options) throws -> [[String: Any]] {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = options.fast ? .fast : .accurate
    request.usesLanguageCorrection = true
    if options.languages.isEmpty {
        if #available(macOS 13.0, *) {
            request.automaticallyDetectsLanguage = true
        }
    } else {
        request.recognitionLanguages = options.languages
    }
    if options.minTextHeight > 0 {
        request.minimumTextHeight = options.minTextHeight
    }
    let handler = VNImageRequestHandler(cgImage: image, options: [:])
    try handler.perform([request])
    var lines: [[String: Any]] = []
    for observation in request.results ?? [] {
        guard let best = observation.topCandidates(1).first else { continue }
        let text = best.string.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { continue }
        // Vision's box has its origin at the bottom left.
        let box = observation.boundingBox
        lines.append([
            "text": text,
            "confidence": (Double(best.confidence) * 1000).rounded() / 1000,
            "x": (Double(box.origin.x) * 10000).rounded() / 10000,
            "y": (Double(1 - box.origin.y - box.size.height) * 10000).rounded() / 10000,
            "w": (Double(box.size.width) * 10000).rounded() / 10000,
            "h": (Double(box.size.height) * 10000).rounded() / 10000,
        ])
    }
    return lines
}

func handle(path: String, options: Options) {
    guard let image = loadImage(path: path) else {
        emit(event: ["type": "error", "path": path, "code": "unreadable", "message": "Could not open the image"])
        return
    }
    do {
        let lines = try recognise(image: image, options: options)
        emit(event: ["type": "result", "path": path, "width": image.width, "height": image.height, "lines": lines])
    } catch {
        emit(event: ["type": "error", "path": path, "code": "ocr_failed", "message": error.localizedDescription])
    }
}

func selfTestImage(text: String) -> CGImage? {
    let width = 1200
    let height = 300
    guard let context = CGContext(
        data: nil,
        width: width,
        height: height,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    ) else { return nil }
    context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: width, height: height))
    let font = CTFontCreateWithName("Helvetica" as CFString, 64, nil)
    let attributes: [NSAttributedString.Key: Any] = [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(red: 0, green: 0, blue: 0, alpha: 1),
    ]
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
    context.textPosition = CGPoint(x: 60, y: 120)
    CTLineDraw(line, context)
    return context.makeImage()
}

func runSelfTest(options: Options) -> Never {
    let expected = "Quarterly roadmap review 2026"
    guard let image = selfTestImage(text: expected) else {
        emit(event: ["type": "selftest", "ok": false, "message": "Could not draw the test image"])
        exit(1)
    }
    do {
        let lines = try recognise(image: image, options: options)
        let text = lines.compactMap { $0["text"] as? String }.joined(separator: " ")
        let ok = text.lowercased().contains("roadmap")
        emit(event: ["type": "selftest", "ok": ok, "text": text])
        exit(ok ? 0 : 1)
    } catch {
        emit(event: ["type": "selftest", "ok": false, "message": error.localizedDescription])
        exit(1)
    }
}

let options = parseOptions()
if CommandLine.arguments.contains("--selftest") {
    runSelfTest(options: options)
}

signal(SIGINT, SIG_DFL)
signal(SIGTERM, SIG_DFL)
emit(event: ["type": "ready"])
while let line = readLine() {
    let path = line.trimmingCharacters(in: .whitespacesAndNewlines)
    if path.isEmpty { continue }
    autoreleasepool {
        handle(path: path, options: options)
    }
}
exit(0)
