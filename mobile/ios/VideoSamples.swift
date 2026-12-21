import AVFoundation
import VideoToolbox

struct VideoSamples {
    private var format: CMVideoFormatDescription?
    private var next: UInt32?
    private var decoder: FrameDecoder?
    var waitingForKey: Bool { format == nil }

    mutating func sample(_ frame: Frame, software: Bool) throws -> CMSampleBuffer? {
        if next != frame.unit {
            format = nil
            decoder = nil
        }
        if format == nil && !frame.key { return nil }
        let (body, incoming) = try unpack(frame)
        if let incoming, format != incoming {
            if software || frame.codec != .h264 {
                decoder = try FrameDecoder(format: incoming, software: software)
            }
            format = incoming
        }
        guard let format, !body.isEmpty else { throw CocoaError(.fileReadCorruptFile) }
        let block = try CMBlockBuffer(length: body.count)
        try body.withUnsafeBytes { try block.replaceDataBytes(with: $0) }
        let time = CMTime(value: Int64(truncatingIfNeeded: frame.timestampUs), timescale: 1_000_000)
        let timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: time, decodeTimeStamp: .invalid)
        let sample = try CMSampleBuffer(dataBuffer: block, formatDescription: format, numSamples: 1,
                                        sampleTimings: [timing], sampleSizes: [body.count])
        let output = try decoder?.decode(sample, timing: timing) ?? sample
        output.sampleAttachments[0][.displayImmediately] = true as CFBoolean
        next = frame.unit &+ 1
        return output
    }

    private func unpack(_ frame: Frame) throws -> (Data, CMVideoFormatDescription?) {
        if frame.codec == .av1 {
            // 一个网络块已经对应一个样本，无需再提交开头的 Temporal Delimiter。
            let body = frame.data.starts(with: [0x12, 0]) ? frame.data.dropFirst(2) : frame.data
            return (body, frame.key ? try av1Format(frame) : nil)
        }
        // Core Media 的 H.264 和 HEVC 样本使用四字节长度前缀，参数集单独交给格式描述。
        let hevc = frame.codec == .hevc
        var parameters = [Data]()
        var body = Data(capacity: frame.data.count)
        for nal in units(frame.data) {
            let header = nal[nal.startIndex]
            let type = hevc ? (header >> 1) & 63 : header & 31
            if hevc ? (32...34).contains(type) : (7...8).contains(type) {
                parameters.append(nal)
            } else {
                withUnsafeBytes(of: UInt32(nal.count).bigEndian) { body.append(contentsOf: $0) }
                body.append(nal)
            }
        }
        guard frame.key else { return (body, nil) }
        guard parameters.count >= (hevc ? 3 : 2) else { throw CocoaError(.fileReadCorruptFile) }
        if hevc { return (body, try CMVideoFormatDescription(hevcParameterSets: parameters)) }
        return (body, try CMVideoFormatDescription(h264ParameterSets: parameters))
    }

    private func av1Format(_ frame: Frame) throws -> CMVideoFormatDescription {
        guard #available(iOS 17, *), let config = frame.av1Config else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let key = kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms as String
        let extensions = [key: ["av1C": config]]
        var description: CMVideoFormatDescription?
        let status = CMVideoFormatDescriptionCreate(
            allocator: nil, codecType: kCMVideoCodecType_AV1,
            width: Int32(frame.codedWidth), height: Int32(frame.codedHeight),
            extensions: extensions as CFDictionary, formatDescriptionOut: &description
        )
        guard status == noErr, let description else { throw CocoaError(.fileReadCorruptFile) }
        return description
    }

    private func units(_ data: Data) -> [Data] {
        let marker = Data([0, 0, 1])
        var result = [Data]()
        var start = data.range(of: marker)?.upperBound
        while let begin = start, begin < data.endIndex {
            let following = data.range(of: marker, in: begin..<data.endIndex)
            var end = following?.lowerBound ?? data.endIndex
            while end > begin && data[end - 1] == 0 { end -= 1 }
            if end > begin { result.append(data[begin..<end]) }
            start = following?.upperBound
        }
        return result
    }
}

// 新格式在所属流的同步会话内解码，避免显示层异步报错时误撤回新流能力。
// H.264 仅在系统渲染器失败后使用这里的软件路径，像素缓冲直接交给原来的显示层。
private final class FrameDecoder {
    private let session: VTDecompressionSession

    init(format: CMVideoFormatDescription, software: Bool) throws {
        var options = [String: Bool]()
        if #available(iOS 17, *) {
            if software {
                options[kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder as String] = false
            } else {
                options[kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder as String] = true
            }
        }
        let attributes = [kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any]]
        var created: VTDecompressionSession?
        let status = VTDecompressionSessionCreate(
            allocator: nil, formatDescription: format,
            decoderSpecification: options as CFDictionary, imageBufferAttributes: attributes as CFDictionary,
            outputCallback: nil, decompressionSessionOut: &created
        )
        guard status == noErr, let created else { throw CocoaError(.fileReadCorruptFile) }
        session = created
    }

    deinit { VTDecompressionSessionInvalidate(session) }

    // 解码在独立播放任务里运行。两个异步标志都关闭时，回调必定在调用返回前完成。
    private final class Output: @unchecked Sendable {
        var image: CVImageBuffer?
    }

    func decode(_ sample: CMSampleBuffer, timing: CMSampleTimingInfo) throws -> CMSampleBuffer {
        let output = Output()
        let status = VTDecompressionSessionDecodeFrame(
            session, sampleBuffer: sample, flags: [], infoFlagsOut: nil
        ) { result, _, image, _, _ in
            if result == noErr { output.image = image }
        }
        guard status == noErr, let image = output.image else { throw CocoaError(.fileReadCorruptFile) }
        var description: CMVideoFormatDescription?
        guard CMVideoFormatDescriptionCreateForImageBuffer(
            allocator: nil, imageBuffer: image, formatDescriptionOut: &description
        ) == noErr, let description else { throw CocoaError(.fileReadCorruptFile) }
        var buffer: CMSampleBuffer?
        var timing = timing
        guard CMSampleBufferCreateReadyWithImageBuffer(
            allocator: nil, imageBuffer: image, formatDescription: description,
            sampleTiming: &timing, sampleBufferOut: &buffer
        ) == noErr, let buffer else { throw CocoaError(.fileReadCorruptFile) }
        return buffer
    }
}
