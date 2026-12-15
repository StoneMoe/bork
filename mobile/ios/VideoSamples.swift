import AVFoundation

// 网络传输使用 Annex B 分隔符，Core Media 的 H.264 样本需要四字节长度前缀。
struct VideoSamples {
    private var format: CMVideoFormatDescription?
    private var next: UInt32?

    mutating func sample(_ frame: Frame) throws -> CMSampleBuffer? {
        if next != frame.unit { format = nil }
        if format == nil && !frame.key { return nil }
        var parameters = [Data]()
        var body = Data(capacity: frame.data.count)
        for nal in units(frame.data) {
            switch nal[nal.startIndex] & 31 {
            case 7, 8: parameters.append(nal)
            default:
                withUnsafeBytes(of: UInt32(nal.count).bigEndian) { body.append(contentsOf: $0) }
                body.append(nal)
            }
        }
        if frame.key {
            guard parameters.count >= 2 else { throw CocoaError(.fileReadCorruptFile) }
            format = try CMVideoFormatDescription(h264ParameterSets: parameters)
        }
        guard let format, !body.isEmpty else { return nil }
        let block = try CMBlockBuffer(length: body.count)
        try body.withUnsafeBytes { try block.replaceDataBytes(with: $0) }
        let time = CMTime(value: Int64(truncatingIfNeeded: frame.timestampUs), timescale: 1_000_000)
        let timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: time, decodeTimeStamp: .invalid)
        let sample = try CMSampleBuffer(dataBuffer: block, formatDescription: format, numSamples: 1,
                                        sampleTimings: [timing], sampleSizes: [body.count])
        sample.sampleAttachments[0][.displayImmediately] = true as CFBoolean
        next = frame.unit &+ 1
        return sample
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
