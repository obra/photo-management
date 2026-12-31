import Foundation
import CoreML
import Vision
import ImageIO
import CoreGraphics

struct Row: Codable {
    let id: Int
    let pass: Int
    let status: String
    let score: Double?
    let utility: Bool?
    let ms: Double?
}
struct Result: Codable {
    let revision: Int
    let mode: String
    let deviceAvailable: Bool
    let rows: [Row]
}
enum Failure: Error { case unavailable, invalid }
@available(macOS 15.0, *)
func requestFor(cpu: Bool) throws -> VNCalculateImageAestheticsScoresRequest {
    let revision = VNCalculateImageAestheticsScoresRequestRevision1
    guard VNCalculateImageAestheticsScoresRequest.supportedRevisions.contains(revision) else { throw Failure.unavailable }
    let request = VNCalculateImageAestheticsScoresRequest()
    request.revision = revision
    if cpu {
        let stages = try request.supportedComputeStageDevices
        guard !stages.isEmpty else { throw Failure.unavailable }
        for (stage, devices) in stages {
            guard let chosen = devices.first(where: { d in
                if case .cpu = d { return true }
                return false
            }) else { throw Failure.unavailable }
            request.setComputeDevice(chosen, for: stage)
        }
        // Confirm explicitly assigned CPU for every declared stage.
        for stage in stages.keys {
            guard let d = request.computeDevice(for: stage), case .cpu = d else { throw Failure.unavailable }
        }
    }
    return request
}
func encode(_ result: Result) throws {
    let data = try JSONEncoder().encode(result)
    FileHandle.standardOutput.write(data)
}
@available(macOS 15.0, *)
func run() throws {
    let args = CommandLine.arguments
    guard args.count == 3, args[2] == "default" || args[2] == "cpu" else { throw Failure.invalid }
    let mode = args[2], cpu = mode == "cpu"
    let base = URL(fileURLWithPath: args[1], isDirectory: true)
    let ids = try JSONDecoder().decode([Int].self, from: Data(contentsOf: base.appendingPathComponent("available.json")))
    guard ids.count <= 47, Set(ids).count == ids.count, ids.allSatisfy({ (1...47).contains($0) }) else { throw Failure.invalid }
    let rev = VNCalculateImageAestheticsScoresRequestRevision1
    do { _ = try requestFor(cpu: cpu) }
    catch {
        try encode(Result(revision: rev, mode: mode, deviceAvailable: false, rows: []))
        return
    }
    var rows: [Row] = []
    for pass in 1...2 {
        for id in ids {
            let row: Row = autoreleasepool {
                let sourceURL = base.appendingPathComponent(String(format: "%03d.jpg", id))
                guard let source = CGImageSourceCreateWithURL(sourceURL as CFURL, nil),
                      let image = CGImageSourceCreateImageAtIndex(source, 0, nil),
                      image.width <= 800, image.height <= 800
                else { return Row(id: id, pass: pass, status: "decode_failed", score: nil, utility: nil, ms: nil) }
                do {
                    let request = try requestFor(cpu: cpu)
                    let handler = VNImageRequestHandler(cgImage: image, orientation: .up, options: [:])
                    let start = DispatchTime.now().uptimeNanoseconds
                    try handler.perform([request])
                    let ms = Double(DispatchTime.now().uptimeNanoseconds - start) / 1e6
                    guard let result = request.results?.first as? VNImageAestheticsScoresObservation,
                          result.overallScore.isFinite, (-1.0...1.0).contains(Double(result.overallScore)), ms.isFinite
                    else { return Row(id: id, pass: pass, status: "no_observation", score: nil, utility: nil, ms: ms) }
                    return Row(id: id, pass: pass, status: "ok", score: Double(result.overallScore), utility: result.isUtility, ms: ms)
                } catch { return Row(id: id, pass: pass, status: "request_failed", score: nil, utility: nil, ms: nil) }
            }
            rows.append(row)
        }
    }
    try encode(Result(revision: rev, mode: mode, deviceAvailable: true, rows: rows))
}
do {
    guard #available(macOS 15.0, *) else { throw Failure.unavailable }
    try run()
} catch {
    // Fixed diagnostic, no path, raw error, host identity or image metadata.
    fputs("vision_pilot_failed\n", stderr)
    exit(2)
}
