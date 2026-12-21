#pragma once

#include <stdint.h>

enum {
    BORK_SCREEN_VIDEO_SOURCE_MONITOR = 0,
    BORK_SCREEN_VIDEO_SOURCE_WINDOW = 1,
    BORK_SCREEN_VIDEO_CODEC_H264_BASELINE = 0,
    BORK_SCREEN_VIDEO_CODEC_H264_MAIN = 1,
    BORK_SCREEN_VIDEO_CODEC_HEVC = 2,
    BORK_SCREEN_VIDEO_CODEC_AV1 = 3,
    BORK_SCREEN_VIDEO_READ_RECONFIGURE = 2,
    BORK_SCREEN_VIDEO_READ_RETRY_ENCODER = 3,
    BORK_SCREEN_VIDEO_SOFTWARE = 1,
    BORK_SCREEN_VIDEO_WARP = 2,
    BORK_SCREEN_VIDEO_DUPLICATION = 4,
    BORK_SCREEN_VIDEO_REQUEST_HEVC = 8,
    BORK_SCREEN_VIDEO_REQUEST_AV1 = 16,
};

typedef struct bork_screen_video_info {
    uint32_t width;
    uint32_t height;
    int32_t codec;
    uint32_t path;
    int32_t fallback_hr;
    uint32_t max_width;
    uint32_t fps;
    uint32_t bitrate;
} bork_screen_video_info;

typedef struct bork_screen_video_frame {
    const uint8_t *data;
    uint32_t length;
    uint32_t display_width;
    uint32_t display_height;
    uint64_t timestamp_us;
    uint32_t duration_us;
    int32_t key_frame;
    int32_t error_hr;
} bork_screen_video_frame;

#ifdef __cplusplus
class BorkScreenVideoCapture;
typedef BorkScreenVideoCapture bork_screen_video_capture;
extern "C" {
#else
typedef struct bork_screen_video_capture bork_screen_video_capture;
#endif

uint32_t bork_screen_video_bitrate(uint32_t width, uint32_t height, uint32_t max_width);
bork_screen_video_capture *bork_screen_video_capture_start(
    int32_t source_kind,
    uintptr_t source_handle,
    uint32_t max_frame_bytes,
    uint32_t max_width,
    uint32_t max_height,
    int32_t full_output,
    uint32_t options,
    bork_screen_video_info *info_out,
    int32_t *result_out);
int32_t bork_screen_video_capture_read(
    bork_screen_video_capture *capture,
    bork_screen_video_frame *frame_out);
int32_t bork_screen_video_capture_force_key_frame(bork_screen_video_capture *capture);
int32_t bork_screen_video_capture_set_limit(bork_screen_video_capture *capture, uint32_t bitrate);
int32_t bork_screen_video_capture_stop(bork_screen_video_capture *capture);
void bork_screen_video_capture_destroy(bork_screen_video_capture *capture);

#ifdef __cplusplus
}
#endif
