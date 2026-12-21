#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#ifndef WINVER
#define WINVER _WIN32_WINNT
#endif

#include <windows.h>
#include <inspectable.h>
#include <roapi.h>
#include <winstring.h>
#include <eventtoken.h>
#include <d3d11.h>
#include <d3d10.h>
#include <dxgi1_6.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mftransform.h>
#include <codecapi.h>
#include <icodecapi.h>
#include <propvarutil.h>
#include <wrl/implements.h>

#include "video_capture_windows.h"
#include "desktop_duplication_windows.h"
#include "hdr_windows.h"

#include <algorithm>
#include <atomic>
#include <bitset>
#include <chrono>
#include <cstdint>
#include <new>
#include <vector>

EXTERN_C const CLSID CLSID_CMSH264EncoderMFT;

// 这里只声明采集所用的 WinRT ABI，避免要求宿主安装 C++/WinRT 投影工具。
struct BorkSizeInt32 {
    INT32 Width;
    INT32 Height;
};

struct BorkTimeSpan {
    INT64 Duration;
};

struct BorkGraphicsCaptureItem;
struct BorkDirect3D11CaptureFrame;
struct BorkDirect3D11CaptureFramePool;
struct BorkGraphicsCaptureSession;

struct BorkFrameArrivedHandler : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE Invoke(
        BorkDirect3D11CaptureFramePool *, IInspectable *) = 0;
};

struct BorkItemClosedHandler : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE Invoke(
        BorkGraphicsCaptureItem *, IInspectable *) = 0;
};

struct BorkGraphicsCaptureItem : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE get_DisplayName(HSTRING *) = 0;
    virtual HRESULT STDMETHODCALLTYPE get_Size(BorkSizeInt32 *) = 0;
    virtual HRESULT STDMETHODCALLTYPE add_Closed(
        BorkItemClosedHandler *, EventRegistrationToken *) = 0;
    virtual HRESULT STDMETHODCALLTYPE remove_Closed(EventRegistrationToken) = 0;
};

struct BorkDirect3D11CaptureFrame : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE get_Surface(IInspectable **) = 0;
    virtual HRESULT STDMETHODCALLTYPE get_SystemRelativeTime(BorkTimeSpan *) = 0;
    virtual HRESULT STDMETHODCALLTYPE get_ContentSize(BorkSizeInt32 *) = 0;
};

struct BorkGraphicsCaptureSession : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE StartCapture() = 0;
};

struct BorkGraphicsCaptureSession5 : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE get_MinUpdateInterval(BorkTimeSpan *) = 0;
    virtual HRESULT STDMETHODCALLTYPE put_MinUpdateInterval(BorkTimeSpan) = 0;
};

struct BorkDirect3D11CaptureFramePool : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE Recreate(
        IInspectable *, INT32, INT32, BorkSizeInt32) = 0;
    virtual HRESULT STDMETHODCALLTYPE TryGetNextFrame(
        BorkDirect3D11CaptureFrame **) = 0;
    virtual HRESULT STDMETHODCALLTYPE add_FrameArrived(
        BorkFrameArrivedHandler *, EventRegistrationToken *) = 0;
    virtual HRESULT STDMETHODCALLTYPE remove_FrameArrived(
        EventRegistrationToken) = 0;
    virtual HRESULT STDMETHODCALLTYPE CreateCaptureSession(
        BorkGraphicsCaptureItem *, BorkGraphicsCaptureSession **) = 0;
    virtual HRESULT STDMETHODCALLTYPE get_DispatcherQueue(IInspectable **) = 0;
};

struct BorkFramePoolStatics : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE CreateFreeThreaded(
        IInspectable *, INT32, INT32, BorkSizeInt32,
        BorkDirect3D11CaptureFramePool **) = 0;
};

struct BorkCaptureItemInterop : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE CreateForWindow(
        HWND, REFIID, void **) = 0;
    virtual HRESULT STDMETHODCALLTYPE CreateForMonitor(
        HMONITOR, REFIID, void **) = 0;
};

struct BorkDxgiInterfaceAccess : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE GetInterface(REFIID, void **) = 0;
};

struct BorkClosable : IInspectable {
    virtual HRESULT STDMETHODCALLTYPE Close() = 0;
};

extern "C" HRESULT WINAPI CreateDirect3D11DeviceFromDXGIDevice(
    IDXGIDevice *, IInspectable **);

extern "C" HRESULT WINAPI MFTEnum2(
    GUID, UINT32, const MFT_REGISTER_TYPE_INFO *,
    const MFT_REGISTER_TYPE_INFO *, IMFAttributes *,
    IMFActivate ***, UINT32 *);

static const GUID bork_iid_capture_item = {
    0x79c3f95b, 0x31f7, 0x4ec2, {0xa4, 0x64, 0x63, 0x2e, 0xf5, 0xd3, 0x07, 0x60}};
static const GUID bork_iid_capture_item_interop = {
    0x3628e81b, 0x3cac, 0x4c60, {0xb7, 0xf4, 0x23, 0xce, 0x0e, 0x0c, 0x33, 0x56}};
static const GUID bork_iid_frame_pool_statics = {
    0x589b103f, 0x6bbc, 0x5df5, {0xa9, 0x91, 0x02, 0xe2, 0x8b, 0x3b, 0x66, 0xd5}};
static const GUID bork_iid_capture_session5 = {
    0x67c0ea62, 0x1f85, 0x5061, {0x92, 0x5a, 0x23, 0x9b, 0xe0, 0xac, 0x09, 0xcb}};
static const GUID bork_iid_frame_handler = {
    0x51a947f7, 0x79cf, 0x5a3e, {0xa3, 0xa5, 0x12, 0x89, 0xcf, 0xa6, 0xdf, 0xe8}};
static const GUID bork_iid_closed_handler = {
    0xe9c610c0, 0xa68c, 0x5bd9, {0x80, 0x21, 0x85, 0x89, 0x34, 0x6e, 0xee, 0xe2}};
static const GUID bork_iid_dxgi_access = {
    0xa9b3d012, 0x3df2, 0x4ee3, {0xb8, 0xd1, 0x86, 0x95, 0xf4, 0x57, 0xd3, 0xc1}};
static const GUID bork_iid_closable = {
    0x30d5a829, 0x7fa4, 0x4026, {0x83, 0xbb, 0xd7, 0x5b, 0xae, 0x4e, 0xa9, 0x9e}};
static const GUID bork_iid_codec_api = {
    0x901db4c7, 0x31ce, 0x41a2, {0x85, 0xdc, 0x8f, 0xa0, 0xbf, 0x41, 0xb8, 0xda}};
static const GUID bork_iid_mf_shutdown = {
    0x97ec2ea4, 0x0e42, 0x4937, {0x97, 0xac, 0x9d, 0x6d, 0x32, 0x88, 0x24, 0xe1}};
static const GUID bork_iid_video_processor_control = {
    0xa3f675d5, 0x6119, 0x4f7f, {0xa1, 0x00, 0x1d, 0x8b, 0x28, 0x0f, 0x0e, 0xfb}};

static const GUID bork_clsid_video_processor = {
    0x88753b26, 0x5b24, 0x49bd, {0xb2, 0xe7, 0x0c, 0x44, 0x5c, 0x78, 0xc9, 0x82}};
static const GUID bork_mft_adapter_luid = {
    0x1d39518c, 0xe220, 0x4da8, {0xa0, 0x7f, 0xba, 0x17, 0x25, 0x52, 0xd6, 0xb1}};
static const GUID bork_xvp_disable_frc = {
    0x2c0afa19, 0x7a97, 0x4d5a, {0x9e, 0xe8, 0x16, 0xd4, 0xfc, 0x51, 0x8d, 0x8c}};

static constexpr LONGLONG bork_key_frame_interval_hns = 20000000;
static constexpr UINT32 bork_max_video_fps = 30;
static constexpr UINT32 bork_min_video_fps = 25;
static constexpr UINT32 bork_min_video_bitrate = 1600000;
static constexpr UINT32 bork_max_video_bitrate = 3200000;
static constexpr UINT64 bork_min_video_pixels = 1280ULL * 720;
static constexpr UINT64 bork_max_video_pixels = 2560ULL * 1440;

static constexpr UINT32 bork_video_bitrate(UINT32 width, UINT32 height, UINT32 max_width) {
    UINT64 pixels = static_cast<UINT64>(width) * height;
    // 只有降档到小画布时才降低码率下限。保留正常共享小窗口时的文字清晰度。
    if (max_width <= 640) return 480000;
    if (max_width <= 960) return 960000;
    if (pixels <= bork_min_video_pixels) return bork_min_video_bitrate;
    if (pixels >= bork_max_video_pixels) return bork_max_video_bitrate;
    return bork_min_video_bitrate + static_cast<UINT32>(
        (pixels - bork_min_video_pixels) *
        (bork_max_video_bitrate - bork_min_video_bitrate) /
        (bork_max_video_pixels - bork_min_video_pixels));
}

static_assert(bork_video_bitrate(1280, 720, 1280) == 1600000);
static_assert(bork_video_bitrate(2560, 1440, 2560) == 3200000);

extern "C" uint32_t bork_screen_video_bitrate(uint32_t width, uint32_t height, uint32_t max_width) {
    return bork_video_bitrate(width, height, max_width);
}

static constexpr bool bork_screen_promotion_worthwhile(
    UINT32 current, UINT32 expanded) {
    // Promotion lasts for the rest of the share. Ignore small resizes that are
    // cheaper to scale inside the current coded frame.
    return static_cast<UINT64>(expanded) * 5 >=
        static_cast<UINT64>(current) * 6;
}

static_assert(!bork_screen_promotion_worthwhile(800, 802));
static_assert(bork_screen_promotion_worthwhile(800, 960));

template <typename T>
static void bork_release(T *&value) {
    if (value != nullptr) {
        value->Release();
        value = nullptr;
    }
}

static void bork_shutdown_transform(IMFTransform *transform) {
    if (transform == nullptr) return;
    IMFShutdown *shutdown = nullptr;
    if (SUCCEEDED(transform->QueryInterface(
            bork_iid_mf_shutdown, reinterpret_cast<void **>(&shutdown)))) {
        shutdown->Shutdown();
    }
    bork_release(shutdown);
}

static HRESULT bork_hresult_from_last_error() {
    DWORD error = GetLastError();
    return HRESULT_FROM_WIN32(error == ERROR_SUCCESS ? ERROR_INVALID_FUNCTION : error);
}

static void bork_set_capture_frame_interval(
    BorkGraphicsCaptureSession *session, LONGLONG frame_duration_hns) {
    BorkGraphicsCaptureSession5 *session5 = nullptr;
    HRESULT result = session->QueryInterface(
        bork_iid_capture_session5, reinterpret_cast<void **>(&session5));
    if (SUCCEEDED(result)) {
        // 合成器按显示器刷新周期采样，预留调度余量。即使系统不支持，编码前也会按时间戳限帧。
        session5->put_MinUpdateInterval({frame_duration_hns * 3 / 4});
    }
    bork_release(session5);
}

static HRESULT bork_set_common_video_type(
    IMFMediaType *type, REFGUID subtype, UINT32 width, UINT32 height, UINT32 fps) {
    HRESULT result = type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
    if (SUCCEEDED(result)) result = type->SetGUID(MF_MT_SUBTYPE, subtype);
    if (SUCCEEDED(result)) result = MFSetAttributeSize(type, MF_MT_FRAME_SIZE, width, height);
    if (SUCCEEDED(result)) result = MFSetAttributeRatio(type, MF_MT_FRAME_RATE, fps, 1);
    if (SUCCEEDED(result)) result = MFSetAttributeRatio(type, MF_MT_PIXEL_ASPECT_RATIO, 1, 1);
    if (SUCCEEDED(result)) result = type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    return result;
}

static void bork_close_winrt(IInspectable *value) {
    if (value == nullptr) return;
    BorkClosable *closable = nullptr;
    if (SUCCEEDED(value->QueryInterface(bork_iid_closable, reinterpret_cast<void **>(&closable)))) {
        closable->Close();
        closable->Release();
    }
}

static HRESULT bork_get_activation_factory(
    PCWSTR runtime_class, REFIID iid, void **factory) {
    HSTRING_HEADER header{};
    HSTRING name = nullptr;
    HRESULT result = WindowsCreateStringReference(
        runtime_class, static_cast<UINT32>(lstrlenW(runtime_class)),
        &header, &name);
    if (SUCCEEDED(result)) result = RoGetActivationFactory(name, iid, factory);
    return result;
}

class BorkFrameHandler final : public BorkFrameArrivedHandler {
public:
    explicit BorkFrameHandler(HANDLE event) : event_(event) {}

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **object) override {
        if (object == nullptr) return E_POINTER;
        *object = nullptr;
        if (iid != IID_IUnknown && iid != IID_IAgileObject && iid != bork_iid_frame_handler) {
            return E_NOINTERFACE;
        }
        *object = this;
        AddRef();
        return S_OK;
    }

    ULONG STDMETHODCALLTYPE AddRef() override {
        return refs_.fetch_add(1, std::memory_order_relaxed) + 1;
    }

    ULONG STDMETHODCALLTYPE Release() override {
        ULONG refs = refs_.fetch_sub(1, std::memory_order_acq_rel) - 1;
        if (refs == 0) delete this;
        return refs;
    }

    HRESULT STDMETHODCALLTYPE Invoke(
        BorkDirect3D11CaptureFramePool *, IInspectable *) override {
        SetEvent(event_);
        return S_OK;
    }

private:
    ~BorkFrameHandler() { CloseHandle(event_); }

    std::atomic<ULONG> refs_{1};
    HANDLE event_;
};

class BorkClosedHandler final : public BorkItemClosedHandler {
public:
    explicit BorkClosedHandler(HANDLE event) : event_(event) {}

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **object) override {
        if (object == nullptr) return E_POINTER;
        *object = nullptr;
        if (iid != IID_IUnknown && iid != IID_IAgileObject && iid != bork_iid_closed_handler) {
            return E_NOINTERFACE;
        }
        *object = this;
        AddRef();
        return S_OK;
    }

    ULONG STDMETHODCALLTYPE AddRef() override {
        return refs_.fetch_add(1, std::memory_order_relaxed) + 1;
    }

    ULONG STDMETHODCALLTYPE Release() override {
        ULONG refs = refs_.fetch_sub(1, std::memory_order_acq_rel) - 1;
        if (refs == 0) delete this;
        return refs;
    }

    HRESULT STDMETHODCALLTYPE Invoke(
        BorkGraphicsCaptureItem *, IInspectable *) override {
        SetEvent(event_);
        return S_OK;
    }

private:
    ~BorkClosedHandler() { CloseHandle(event_); }

    std::atomic<ULONG> refs_{1};
    HANDLE event_;
};

// 每次只订阅一个事件。回调独立持有通知句柄，停止共享后到达的回调不访问采集对象。
class BorkEncoderEvents final : public Microsoft::WRL::RuntimeClass<
    Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>, IMFAsyncCallback> {
public:
    ~BorkEncoderEvents() {
        if (ready_) CloseHandle(ready_);
    }

    HANDLE Ready() const { return ready_; }

    HRESULT Start(IMFMediaEventGenerator *source) {
        ready_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!ready_) return bork_hresult_from_last_error();
        return source->BeginGetEvent(this, source);
    }

    HRESULT STDMETHODCALLTYPE GetParameters(DWORD *, DWORD *) override { return E_NOTIMPL; }

    HRESULT STDMETHODCALLTYPE Invoke(IMFAsyncResult *result) override {
        Microsoft::WRL::ComPtr<IMFMediaEventGenerator> source;
        Microsoft::WRL::ComPtr<IMFMediaEvent> event;
        status_ = result->GetStateNoAddRef()->QueryInterface(IID_PPV_ARGS(&source));
        if (SUCCEEDED(status_)) status_ = source->EndGetEvent(result, &event);
        if (SUCCEEDED(status_)) status_ = event->GetType(&type_);
        if (SUCCEEDED(status_)) {
            HRESULT status;
            HRESULT hr = event->GetStatus(&status);
            status_ = FAILED(hr) ? hr : status;
        }
        SetEvent(ready_);
        return S_OK;
    }

    HRESULT Take(IMFMediaEventGenerator *source, MediaEventType *type) {
        DWORD wait = WaitForSingleObject(ready_, 0);
        if (wait == WAIT_TIMEOUT) return S_FALSE;
        if (wait == WAIT_FAILED) return bork_hresult_from_last_error();
        if (FAILED(status_)) return status_;
        *type = type_;
        // 采集线程取走结果后才重新订阅，下一次回调不会覆盖尚未读取的事件。
        ResetEvent(ready_);
        return source->BeginGetEvent(this, source);
    }

private:
    HANDLE ready_ = nullptr;
    MediaEventType type_ = MEError;
    HRESULT status_ = S_OK;
};

struct BorkEncoderFormat {
    const GUID &subtype;
    UINT32 profile;
    int32_t codec;
};

static const BorkEncoderFormat bork_h264{
    MFVideoFormat_H264, eAVEncH264VProfile_Main, BORK_SCREEN_VIDEO_CODEC_H264_MAIN};
static const BorkEncoderFormat bork_hevc{
    MFVideoFormat_HEVC, eAVEncH265VProfile_Main_420_8, BORK_SCREEN_VIDEO_CODEC_HEVC};
static const BorkEncoderFormat bork_av1{
    MFVideoFormat_AV1, eAVEncAV1VProfile_Main_420_8, BORK_SCREEN_VIDEO_CODEC_AV1};

static const BorkEncoderFormat *bork_encoder_format(uint32_t options) {
    switch (options & (BORK_SCREEN_VIDEO_REQUEST_HEVC | BORK_SCREEN_VIDEO_REQUEST_AV1)) {
    case 0: return &bork_h264;
    case BORK_SCREEN_VIDEO_REQUEST_HEVC: return &bork_hevc;
    case BORK_SCREEN_VIDEO_REQUEST_AV1: return &bork_av1;
    default: return nullptr;
    }
}

struct BorkNativeFrame {
    BorkDirect3D11CaptureFrame *frame = nullptr;
    ID3D11Texture2D *texture = nullptr;
    BorkSizeInt32 size{};
    INT64 time_hns = 0;
};

class BorkScreenVideoCapture {
public:
    HRESULT Initialize(
        int32_t source_kind, uintptr_t source_handle,
        uint32_t max_frame_bytes, uint32_t max_width, uint32_t max_height,
        bool full_output, uint32_t options, bork_screen_video_info *info);
    HRESULT Read(bork_screen_video_frame *frame);
    HRESULT ForceKeyFrame();
    HRESULT SetVideoLimit(UINT32 bitrate);
    HRESULT Stop();
    ~BorkScreenVideoCapture();

private:
    HRESULT InitializeRuntime();
    HRESULT InitializeEvents();
    HRESULT OpenSource(bork_screen_video_info *info);
    HRESULT CreateDevice(bork_screen_video_info *info);
    HRESULT InitializeDevice(bork_screen_video_info *info);
    HRESULT SelectSource(bork_screen_video_info *info);
    HRESULT InitializeSource();
    HRESULT InitializeFramePool();
    HRESULT InitializeVideoProcessor(bork_screen_video_info *info);
    HRESULT StartTransforms(bork_screen_video_info *info);
    HRESULT ConfigureVideoProcessor();
    HRESULT InitializeEncoder(bork_screen_video_info *info);
    HRESULT InitializeH264(bork_screen_video_info *info);
    void SelectSize(bool limit_to_hd);
    LONGLONG FrameDuration() const {
        const UINT32 fps = congested_ ? bork_min_video_fps : frame_rate_;
        return 10000000 / fps;
    }
    UINT32 Bitrate() const {
        return bork_video_bitrate(output_width_, output_height_, max_output_width_);
    }
    HRESULT CreateCaptureItem(
        BorkCaptureItemInterop *interop, int32_t kind, uintptr_t handle);
    HRESULT ConfigureVideoProcessorInput(BorkSizeInt32 size);
    HRESULT ConfigureVideoProcessorGeometry(BorkSizeInt32 size);
    HRESULT CreateProcessorType(
        REFGUID subtype, BorkSizeInt32 size, bool input, IMFMediaType **type);

    HRESULT TryHardwareEncoders(int32_t *codec);
    HRESULT BindHardwareEncoder();
    HRESULT StartEncoder(int32_t *codec);
    void ReleaseEncoder();
    HRESULT CreateEncoderTypes(UINT32 profile, IMFMediaType **input, IMFMediaType **output);
    HRESULT ConfigureEncoderTypes(UINT32 profile);
    HRESULT ConfigureEncoderCodec();

    HRESULT PumpEncoderEvents();
    HRESULT WaitForProgress(DWORD timeout, bool *frame_ready = nullptr);
    HRESULT PollFrame(BorkNativeFrame *frame, bool *found);
    HRESULT PollDesktop(BorkNativeFrame *frame, bool *found);
    HRESULT TakeReadyFrame(BorkNativeFrame *frame, bool *found);
    HRESULT TakeLatestFrame(BorkNativeFrame *frame);
    HRESULT OpenFrame(BorkDirect3D11CaptureFrame *frame, BorkNativeFrame *value);
    void ReleaseFrame(BorkNativeFrame *frame);
    HRESULT RefreshVideoInput(BorkSizeInt32 size, bool resized);
    bool UpdateDisplay();
    DXGI_FORMAT CaptureFormat() const;
    bool ShouldPromote(BorkSizeInt32 size) const;
    bool ShouldEncode(INT64 time_hns);

    HRESULT PumpOnce(bork_screen_video_frame *output, bool *produced);
    HRESULT PumpHardwareEncoder(bork_screen_video_frame *output, bool *produced);
    HRESULT SubmitFrame(BorkNativeFrame *frame);
    HRESULT RepeatWindowFrame();
    HRESULT MakeInputSample(BorkNativeFrame *frame, IMFSample **sample);
    HRESULT ProcessVideoProcessor(IMFSample *input, IMFSample **output);
    HRESULT SubmitEncoderInput(IMFSample *input);
    HRESULT TakeEncoderOutput(bork_screen_video_frame *output);
    HRESULT RequestEncoderKeyFrame(IMFSample *input);
    HRESULT ReadEncoderOutput(IMFSample *sample, bork_screen_video_frame *output);
    HRESULT CopyEncodedBytes(IMFSample *sample, bool *key_frame);
    HRESULT PrepareAV1(bool *key_frame);
    HRESULT PrepareAnnexB(bool *key_frame);
    HRESULT RefreshSequenceHeader();

    HMONITOR CurrentMonitor() const;
    static void FitOutput(
        BorkSizeInt32 input, UINT32 max_width, UINT32 max_height,
        UINT32 *width, UINT32 *height);
    static RECT AspectFitRectangle(
        BorkSizeInt32 input, UINT32 output_width, UINT32 output_height);

    bool ro_initialized_ = false;
    bool mf_started_ = false;
    bool transforms_started_ = false;

    HANDLE stop_event_ = nullptr;
    HANDLE frame_event_ = nullptr;
    HANDLE closed_event_ = nullptr;
    BorkFrameHandler *frame_handler_ = nullptr;
    BorkClosedHandler *closed_handler_ = nullptr;

    ID3D11Device *device_ = nullptr;
    IMFDXGIDeviceManager *device_manager_ = nullptr;
    UINT device_manager_token_ = 0;
    IInspectable *winrt_device_ = nullptr;
    BorkDesktopDuplication desktop_;

    BorkGraphicsCaptureItem *capture_item_ = nullptr;
    BorkDirect3D11CaptureFramePool *frame_pool_ = nullptr;
    BorkGraphicsCaptureSession *capture_session_ = nullptr;
    EventRegistrationToken frame_token_{};
    EventRegistrationToken closed_token_{};
    BorkSizeInt32 input_size_{};
    HMONITOR input_monitor_ = nullptr;
    ULONGLONG next_display_check_ = 0;
    float sdr_white_ = 0;
    BorkToneMapper tone_mapper_;
    int32_t source_kind_ = BORK_SCREEN_VIDEO_SOURCE_MONITOR;
    uintptr_t source_handle_ = 0;

    IMFTransform *video_processor_ = nullptr;
    IMFVideoProcessorControl *video_processor_control_ = nullptr;
    IMFTransform *encoder_ = nullptr;
    const BorkEncoderFormat *format_ = nullptr;
    IMFMediaEventGenerator *encoder_events_ = nullptr;
    Microsoft::WRL::ComPtr<BorkEncoderEvents> encoder_callback_;
    ICodecAPI *codec_api_ = nullptr;
    IMFSample *processor_output_sample_ = nullptr;
    Microsoft::WRL::ComPtr<IMFSample> last_window_frame_; // 静止时用已转换的 NV12 画面补关键帧。
    IMFSample *encoder_output_sample_ = nullptr;
    UINT32 encoder_need_input_ = 0;
    UINT32 encoder_have_output_ = 0;
    UINT32 frame_rate_ = bork_max_video_fps;
    bool congested_ = false;

    UINT32 output_width_ = 0;
    UINT32 output_height_ = 0;
    UINT32 max_output_width_ = 0;
    UINT32 max_output_height_ = 0;
    UINT32 display_width_ = 0;
    UINT32 display_height_ = 0;
    UINT32 max_frame_bytes_ = 0;
    bool full_output_ = false;
    std::atomic<bool> force_key_frame_{true};
    INT64 next_key_frame_hns_ = 0;
    INT64 first_time_hns_ = -1;
    INT64 next_frame_hns_ = -1;
    std::vector<uint8_t> sequence_header_;
    std::vector<uint8_t> encoded_frame_;
};

HRESULT BorkScreenVideoCapture::InitializeRuntime() {
    HRESULT result = RoInitialize(RO_INIT_MULTITHREADED);
    if (result != RPC_E_CHANGED_MODE && FAILED(result)) return result;
    ro_initialized_ = result != RPC_E_CHANGED_MODE;
    result = MFStartup(MF_VERSION, MFSTARTUP_LITE);
    if (SUCCEEDED(result)) mf_started_ = true;
    return result;
}

HRESULT BorkScreenVideoCapture::InitializeEvents() {
    stop_event_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    frame_event_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    closed_event_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (stop_event_ == nullptr || frame_event_ == nullptr ||
        closed_event_ == nullptr) {
        return bork_hresult_from_last_error();
    }
    frame_handler_ = new (std::nothrow) BorkFrameHandler(frame_event_);
    closed_handler_ = new (std::nothrow) BorkClosedHandler(closed_event_);
    if (frame_handler_ == nullptr || closed_handler_ == nullptr) return E_OUTOFMEMORY;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::CreateDevice(bork_screen_video_info *info) {
    const D3D_FEATURE_LEVEL levels[] = {
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
    };
    const auto create = [&](D3D_DRIVER_TYPE type, UINT flags) {
        return D3D11CreateDevice(
            desktop_.Adapter(), type, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT | flags,
            levels, ARRAYSIZE(levels), D3D11_SDK_VERSION, &device_, nullptr, nullptr);
    };
    if (!(info->path & BORK_SCREEN_VIDEO_WARP)) {
        auto type = desktop_.Adapter() ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE;
        HRESULT result = create(type, D3D11_CREATE_DEVICE_VIDEO_SUPPORT);
        if (SUCCEEDED(result)) return S_OK;
        if (info->fallback_hr == 0) info->fallback_hr = result;
        result = create(type, 0);
        if (SUCCEEDED(result)) return S_OK;
    }
    if (desktop_.Adapter() || format_ != &bork_h264) return DXGI_ERROR_UNSUPPORTED;
    info->path |= BORK_SCREEN_VIDEO_WARP | BORK_SCREEN_VIDEO_SOFTWARE;
    return create(D3D_DRIVER_TYPE_WARP, 0);
}

HRESULT BorkScreenVideoCapture::InitializeDevice(bork_screen_video_info *info) {
    HRESULT result = CreateDevice(info);
    if (FAILED(result)) return result;

    ID3D10Multithread *multithread = nullptr;
    result = device_->QueryInterface(IID_ID3D10Multithread,
        reinterpret_cast<void **>(&multithread));
    if (SUCCEEDED(result)) multithread->SetMultithreadProtected(TRUE);
    bork_release(multithread);
    if (FAILED(result)) return result;

    result = MFCreateDXGIDeviceManager(&device_manager_token_, &device_manager_);
    if (SUCCEEDED(result)) {
        result = device_manager_->ResetDevice(device_, device_manager_token_);
    }
    if (FAILED(result)) return result;

    if (desktop_.Adapter()) return S_OK;
    IDXGIDevice *dxgi_device = nullptr;
    result = device_->QueryInterface(IID_IDXGIDevice,
        reinterpret_cast<void **>(&dxgi_device));
    if (SUCCEEDED(result)) {
        result = CreateDirect3D11DeviceFromDXGIDevice(dxgi_device, &winrt_device_);
    }
    bork_release(dxgi_device);
    return result;
}

HRESULT BorkScreenVideoCapture::CreateCaptureItem(
    BorkCaptureItemInterop *interop, int32_t kind, uintptr_t handle) {
    if (kind == BORK_SCREEN_VIDEO_SOURCE_MONITOR) {
        return interop->CreateForMonitor(
            reinterpret_cast<HMONITOR>(handle), bork_iid_capture_item,
            reinterpret_cast<void **>(&capture_item_));
    }
    if (kind == BORK_SCREEN_VIDEO_SOURCE_WINDOW) {
        return interop->CreateForWindow(
            reinterpret_cast<HWND>(handle), bork_iid_capture_item,
            reinterpret_cast<void **>(&capture_item_));
    }
    return E_INVALIDARG;
}

HRESULT BorkScreenVideoCapture::SelectSource(bork_screen_video_info *info) {
    const bool duplicate = (info->path & BORK_SCREEN_VIDEO_DUPLICATION) != 0;
    BorkCaptureItemInterop *interop = nullptr;
    HRESULT result = duplicate ? E_NOINTERFACE : bork_get_activation_factory(
        L"Windows.Graphics.Capture.GraphicsCaptureItem",
        bork_iid_capture_item_interop,
        reinterpret_cast<void **>(&interop));
    if (FAILED(result)) {
        // 仅在系统缺少 WGC 接口时改用同一台显示器。权限、策略、来源错误原样返回。
        if (source_kind_ != BORK_SCREEN_VIDEO_SOURCE_MONITOR) return result;
        if (result != REGDB_E_CLASSNOTREG && result != E_NOINTERFACE) return result;
        if (!duplicate && info->fallback_hr == 0) info->fallback_hr = result;
        info->path |= BORK_SCREEN_VIDEO_DUPLICATION;
        return desktop_.Select(CurrentMonitor());
    }
    result = CreateCaptureItem(interop, source_kind_, source_handle_);
    bork_release(interop);
    return result;
}

HRESULT BorkScreenVideoCapture::InitializeSource() {
    UpdateDisplay();
    HRESULT result;
    if (desktop_.Adapter()) {
        result = desktop_.Start(device_, CaptureFormat(), &input_size_.Width, &input_size_.Height);
    } else {
        result = capture_item_->get_Size(&input_size_);
    }
    if (FAILED(result)) return result;
    if (input_size_.Width < 2 || input_size_.Height < 2) return E_INVALIDARG;
    return desktop_.Adapter() ? S_OK : InitializeFramePool();
}

void BorkScreenVideoCapture::SelectSize(bool limit_to_hd) {
    if (limit_to_hd) {
        max_output_width_ = (std::min)(max_output_width_, 1920U);
        max_output_height_ = (std::min)(max_output_height_, 1080U);
    }
    if (full_output_) {
        output_width_ = max_output_width_;
        output_height_ = max_output_height_;
    } else {
        FitOutput(
            input_size_, max_output_width_, max_output_height_,
            &output_width_, &output_height_);
    }
}

HRESULT BorkScreenVideoCapture::InitializeFramePool() {
    BorkFramePoolStatics *statics = nullptr;
    HRESULT result = bork_get_activation_factory(
        L"Windows.Graphics.Capture.Direct3D11CaptureFramePool",
        bork_iid_frame_pool_statics,
        reinterpret_cast<void **>(&statics));
    if (SUCCEEDED(result)) {
        result = statics->CreateFreeThreaded(
            winrt_device_, CaptureFormat(), 2,
            input_size_, &frame_pool_);
    }
    bork_release(statics);
    if (FAILED(result)) return result;

    result = frame_pool_->CreateCaptureSession(capture_item_, &capture_session_);
    if (SUCCEEDED(result)) {
        result = frame_pool_->add_FrameArrived(frame_handler_, &frame_token_);
    }
    if (SUCCEEDED(result)) {
        result = capture_item_->add_Closed(closed_handler_, &closed_token_);
    }
    return result;
}

HRESULT BorkScreenVideoCapture::CreateProcessorType(
    REFGUID subtype, BorkSizeInt32 size, bool input, IMFMediaType **type) {
    IMFMediaType *value = nullptr;
    HRESULT result = MFCreateMediaType(&value);
    if (SUCCEEDED(result)) {
        result = bork_set_common_video_type(
            value, subtype, static_cast<UINT32>(size.Width),
            static_cast<UINT32>(size.Height), frame_rate_);
    }
    if (SUCCEEDED(result)) result = value->SetUINT32(
        MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709);
    if (SUCCEEDED(result)) result = value->SetUINT32(
        MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709);
    if (SUCCEEDED(result)) result = value->SetUINT32(
        MF_MT_VIDEO_NOMINAL_RANGE, input ? MFNominalRange_0_255 : MFNominalRange_16_235);
    if (FAILED(result)) {
        bork_release(value);
        return result;
    }
    *type = value;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::ConfigureVideoProcessorInput(BorkSizeInt32 size) {
    if (sdr_white_ > 0) {
        HRESULT result = tone_mapper_.Configure(device_, size.Width, size.Height, sdr_white_);
        if (FAILED(result)) return result;
    }
    IMFMediaType *type = nullptr;
    HRESULT result = CreateProcessorType(MFVideoFormat_ARGB32, size, true, &type);
    if (SUCCEEDED(result) && transforms_started_) {
        result = video_processor_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
    }
    if (SUCCEEDED(result)) result = video_processor_->SetInputType(0, type, 0);
    bork_release(type);
    if (SUCCEEDED(result)) result = ConfigureVideoProcessorGeometry(size);
    if (SUCCEEDED(result) && transforms_started_) {
        result = video_processor_->ProcessMessage(
            MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    }
    return result;
}

HRESULT BorkScreenVideoCapture::InitializeVideoProcessor(bork_screen_video_info *info) {
    HRESULT result = CoCreateInstance(
        bork_clsid_video_processor, nullptr, CLSCTX_INPROC_SERVER,
        IID_IMFTransform, reinterpret_cast<void **>(&video_processor_));
    if (FAILED(result)) return result;

    result = video_processor_->QueryInterface(
        bork_iid_video_processor_control,
        reinterpret_cast<void **>(&video_processor_control_));
    if (FAILED(result)) return result;

    IMFAttributes *attributes = nullptr;
    result = video_processor_->GetAttributes(&attributes);
    if (SUCCEEDED(result)) result = attributes->SetUINT32(bork_xvp_disable_frc, TRUE);
    if (SUCCEEDED(result)) result = attributes->SetUINT32(MF_LOW_LATENCY, TRUE);
    bork_release(attributes);
    if (FAILED(result)) return result;

    // WARP 没有 D3D11 视频处理接口。系统软编可直接接收 CPU 转换后的 NV12。
    if (info->path & BORK_SCREEN_VIDEO_WARP) return S_OK;
    result = video_processor_->ProcessMessage(
        MFT_MESSAGE_SET_D3D_MANAGER,
        reinterpret_cast<ULONG_PTR>(device_manager_));
    if (FAILED(result)) {
        if (info->fallback_hr == 0) info->fallback_hr = result;
        info->path |= BORK_SCREEN_VIDEO_SOFTWARE;
    }
    return S_OK;
}

HRESULT BorkScreenVideoCapture::ConfigureVideoProcessor() {
    BorkSizeInt32 output_size{
        static_cast<INT32>(output_width_),
        static_cast<INT32>(output_height_)};
    IMFMediaType *output = nullptr;
    HRESULT result = CreateProcessorType(MFVideoFormat_NV12, output_size, false, &output);
    if (SUCCEEDED(result)) result = output->SetUINT32(
        MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709);
    if (SUCCEEDED(result)) result = output->SetUINT32(
        MF_MT_VIDEO_CHROMA_SITING, MFVideoChromaSubsampling_MPEG2);
    if (SUCCEEDED(result)) result = video_processor_->SetOutputType(0, output, 0);
    bork_release(output);
    if (FAILED(result)) return result;
    return ConfigureVideoProcessorInput(input_size_);
}

void BorkScreenVideoCapture::FitOutput(
    BorkSizeInt32 input, UINT32 max_width, UINT32 max_height,
    UINT32 *width, UINT32 *height) {
    UINT32 source_width = static_cast<UINT32>(input.Width) & ~1U;
    UINT32 source_height = static_cast<UINT32>(input.Height) & ~1U;
    if (source_width > max_width || source_height > max_height) {
        UINT64 scaled_width = static_cast<UINT64>(source_width) * max_height;
        UINT64 scaled_height = static_cast<UINT64>(source_height) * max_width;
        if (scaled_width <= scaled_height) {
            source_width = static_cast<UINT32>(scaled_width / source_height) & ~1U;
            source_height = max_height;
        } else {
            source_height = static_cast<UINT32>(scaled_height / source_width) & ~1U;
            source_width = max_width;
        }
    }
    *width = source_width;
    *height = source_height;
    if (*width < 2) *width = 2;
    if (*height < 2) *height = 2;
}

RECT BorkScreenVideoCapture::AspectFitRectangle(
    BorkSizeInt32 input, UINT32 output_width, UINT32 output_height) {
    UINT64 input_width = static_cast<UINT32>(input.Width);
    UINT64 input_height = static_cast<UINT32>(input.Height);
    UINT32 width = static_cast<UINT32>(input_width);
    UINT32 height = static_cast<UINT32>(input_height);
    // Keep small windows at native size. The decoded canvas performs the only
    // enlargement needed for the viewer's chosen preview size.
    if (input_width > output_width || input_height > output_height) {
        width = output_width;
        height = output_height;
        if (input_width * output_height > static_cast<UINT64>(output_width) * input_height) {
            height = static_cast<UINT32>(input_height * output_width / input_width);
        } else {
            width = static_cast<UINT32>(input_width * output_height / input_height);
        }
    }
    width &= ~1U;
    height &= ~1U;
    if (width < 2) width = 2;
    if (height < 2) height = 2;
    LONG left = static_cast<LONG>(((output_width - width) / 2) & ~1U);
    LONG top = static_cast<LONG>(((output_height - height) / 2) & ~1U);
    return {left, top, left + static_cast<LONG>(width), top + static_cast<LONG>(height)};
}

bool BorkScreenVideoCapture::ShouldPromote(BorkSizeInt32 size) const {
    if (source_kind_ != BORK_SCREEN_VIDEO_SOURCE_WINDOW || full_output_) {
        return false;
    }
    BorkSizeInt32 source{
        static_cast<INT32>(static_cast<UINT32>(size.Width) & ~1U),
        static_cast<INT32>(static_cast<UINT32>(size.Height) & ~1U)};
    RECT current = AspectFitRectangle(source, output_width_, output_height_);
    RECT full = AspectFitRectangle(source, max_output_width_, max_output_height_);
    return bork_screen_promotion_worthwhile(
               static_cast<UINT32>(current.right - current.left),
               static_cast<UINT32>(full.right - full.left)) ||
        bork_screen_promotion_worthwhile(
               static_cast<UINT32>(current.bottom - current.top),
               static_cast<UINT32>(full.bottom - full.top));
}

HRESULT BorkScreenVideoCapture::ConfigureVideoProcessorGeometry(BorkSizeInt32 size) {
    // 在固定编码尺寸内保持原始宽高比，记录不含黑边的画面尺寸供接收端显示。
    MFARGB black{0, 0, 0, 255};
    HRESULT result = video_processor_control_->SetBorderColor(&black);
    RECT source{
        0, 0,
        static_cast<LONG>(static_cast<UINT32>(size.Width) & ~1U),
        static_cast<LONG>(static_cast<UINT32>(size.Height) & ~1U)};
    // 右侧和底部最多裁去一个像素，匹配 NV12 的偶数尺寸。
    if (SUCCEEDED(result)) {
        result = video_processor_control_->SetSourceRectangle(&source);
    }
    BorkSizeInt32 source_size{source.right, source.bottom};
    RECT destination = AspectFitRectangle(
        source_size, output_width_, output_height_);
    if (SUCCEEDED(result)) {
        result = video_processor_control_->SetDestinationRectangle(&destination);
    }
    if (SUCCEEDED(result)) {
        display_width_ = static_cast<UINT32>(destination.right - destination.left);
        display_height_ = static_cast<UINT32>(destination.bottom - destination.top);
    }
    return result;
}

static HRESULT bork_device_adapter_luid(ID3D11Device *device, LUID *luid) {
    IDXGIDevice *dxgi_device = nullptr;
    HRESULT result = device->QueryInterface(
        IID_IDXGIDevice, reinterpret_cast<void **>(&dxgi_device));
    IDXGIAdapter *adapter = nullptr;
    if (SUCCEEDED(result)) result = dxgi_device->GetAdapter(&adapter);
    DXGI_ADAPTER_DESC description{};
    if (SUCCEEDED(result)) result = adapter->GetDesc(&description);
    if (SUCCEEDED(result)) *luid = description.AdapterLuid;
    bork_release(adapter);
    bork_release(dxgi_device);
    return result;
}

static void bork_release_activations(IMFActivate **values, UINT32 count) {
    if (values == nullptr) return;
    for (UINT32 index = 0; index < count; ++index) {
        bork_release(values[index]);
    }
    CoTaskMemFree(values);
}

static HRESULT bork_hardware_encoders(
    ID3D11Device *device, REFGUID subtype, IMFActivate ***activations, UINT32 *count) {
    // 限定在采集设备上，避免在独显与集显之间逐帧搬运像素。
    LUID adapter_luid{};
    HRESULT result = bork_device_adapter_luid(device, &adapter_luid);
    if (FAILED(result)) return result;

    IMFAttributes *attributes = nullptr;
    result = MFCreateAttributes(&attributes, 1);
    if (SUCCEEDED(result)) {
        result = attributes->SetBlob(
            bork_mft_adapter_luid,
            reinterpret_cast<const UINT8 *>(&adapter_luid),
            sizeof(adapter_luid));
    }

    MFT_REGISTER_TYPE_INFO input{MFMediaType_Video, MFVideoFormat_NV12};
    MFT_REGISTER_TYPE_INFO output{MFMediaType_Video, subtype};
    UINT32 flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    if (SUCCEEDED(result)) {
        result = MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER, flags,
            &input, &output, attributes, activations, count);
    }
    bork_release(attributes);
    return result;
}

HRESULT BorkScreenVideoCapture::TryHardwareEncoders(int32_t *codec) {
    IMFActivate **activations = nullptr;
    UINT32 count = 0;
    HRESULT result = bork_hardware_encoders(device_, format_->subtype, &activations, &count);
    if (FAILED(result)) return result;
    result = MF_E_TOPO_CODEC_NOT_FOUND;
    for (UINT32 i = 0; i < count; ++i) {
        result = activations[i]->ActivateObject(
            IID_IMFTransform, reinterpret_cast<void **>(&encoder_));
        if (SUCCEEDED(result)) result = BindHardwareEncoder();
        if (SUCCEEDED(result)) result = StartEncoder(codec);
        if (SUCCEEDED(result)) break;
        ReleaseEncoder();
    }
    bork_release_activations(activations, count);
    return result;
}

HRESULT BorkScreenVideoCapture::CreateEncoderTypes(
    UINT32 profile, IMFMediaType **input, IMFMediaType **output) {
    IMFMediaType *input_type = nullptr;
    HRESULT result = MFCreateMediaType(&input_type);
    if (SUCCEEDED(result)) {
        result = bork_set_common_video_type(
            input_type, MFVideoFormat_NV12, output_width_, output_height_, frame_rate_);
    }
    if (SUCCEEDED(result)) result = input_type->SetUINT32(
        MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709);
    if (SUCCEEDED(result)) result = input_type->SetUINT32(
        MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709);
    if (SUCCEEDED(result)) result = input_type->SetUINT32(
        MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709);
    if (SUCCEEDED(result)) result = input_type->SetUINT32(
        MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235);
    if (FAILED(result)) {
        bork_release(input_type);
        return result;
    }

    IMFMediaType *output_type = nullptr;
    result = MFCreateMediaType(&output_type);
    if (SUCCEEDED(result)) {
        result = bork_set_common_video_type(
            output_type, format_->subtype, output_width_, output_height_, frame_rate_);
    }
    if (SUCCEEDED(result)) result = output_type->SetUINT32(MF_MT_AVG_BITRATE, Bitrate());
    if (SUCCEEDED(result)) result = output_type->SetUINT32(MF_MT_MPEG2_PROFILE, profile);
    // 让编码器按尺寸和帧率选择 Level。固定 Level 5 会排除只支持 1080p 的设备。
    if (FAILED(result)) {
        bork_release(input_type);
        bork_release(output_type);
        return result;
    }
    *input = input_type;
    *output = output_type;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::ConfigureEncoderTypes(UINT32 profile) {
    IMFMediaType *input = nullptr;
    IMFMediaType *output = nullptr;
    HRESULT result = CreateEncoderTypes(profile, &input, &output);
    if (SUCCEEDED(result)) result = encoder_->SetOutputType(0, output, 0);
    if (SUCCEEDED(result)) result = encoder_->SetInputType(0, input, 0);
    bork_release(input);
    bork_release(output);
    return result;
}

static HRESULT bork_try_set_codec_uint32(ICodecAPI *codec, const GUID &key, UINT32 value) {
    VARIANT setting;
    VariantInit(&setting);
    setting.vt = VT_UI4;
    setting.ulVal = value;
    return codec->SetValue(&key, &setting);
}

static void bork_try_set_codec_bool(ICodecAPI *codec, const GUID &key, bool value) {
    VARIANT setting;
    VariantInit(&setting);
    setting.vt = VT_BOOL;
    setting.boolVal = value ? VARIANT_TRUE : VARIANT_FALSE;
    codec->SetValue(&key, &setting);
}

HRESULT BorkScreenVideoCapture::ConfigureEncoderCodec() {
    HRESULT result = encoder_->QueryInterface(
        bork_iid_codec_api, reinterpret_cast<void **>(&codec_api_));
    if (FAILED(result)) return result;

    // Hardware vendors expose different optional controls. The media type and
    // MF_LOW_LATENCY are authoritative; these standard controls improve the
    // result where the selected driver supports them.
    bork_try_set_codec_bool(codec_api_, CODECAPI_AVLowLatencyMode, true);
    if (!encoder_events_) {
        // 限制软编并发，给语音和游戏保留余量。
        bork_try_set_codec_uint32(codec_api_, CODECAPI_AVEncNumWorkerThreads, 2);
    }
    bork_try_set_codec_uint32(
        codec_api_, CODECAPI_AVEncCommonRateControlMode,
        eAVEncCommonRateControlMode_CBR);
    bork_try_set_codec_uint32(codec_api_, CODECAPI_AVEncCommonMeanBitRate, Bitrate());
    // 编码器只预留约 100 ms 的码量。协议单帧上限远大于这个缓冲，不能用来控制突发。
    bork_try_set_codec_uint32(codec_api_, CODECAPI_AVEncCommonBufferSize, Bitrate() / 80);
    bork_try_set_codec_uint32(
        codec_api_, CODECAPI_AVEncMPVGOPSize, frame_rate_ * 2);
    bork_try_set_codec_uint32(
        codec_api_, CODECAPI_AVEncMPVDefaultBPictureCount, 0);
    return S_OK;
}

static HRESULT bork_allocate_output_sample(IMFTransform *transform, UINT32 minimum, IMFSample **sample) {
    MFT_OUTPUT_STREAM_INFO info{};
    HRESULT result = transform->GetOutputStreamInfo(0, &info);
    if (FAILED(result)) return result;
    DWORD supplied = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES |
        MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES;
    if ((info.dwFlags & supplied) != 0) return S_OK;

    UINT32 capacity = std::max<UINT32>(info.cbSize, minimum);
    // MFCreateAlignedMemoryBuffer takes the alignment mask, not the byte count.
    UINT32 alignment = info.cbAlignment > 1
        ? info.cbAlignment - 1
        : MF_1_BYTE_ALIGNMENT;
    IMFMediaBuffer *buffer = nullptr;
    result = MFCreateSample(sample);
    if (SUCCEEDED(result)) {
        result = MFCreateAlignedMemoryBuffer(capacity, alignment, &buffer);
    }
    if (SUCCEEDED(result)) result = (*sample)->AddBuffer(buffer);
    bork_release(buffer);
    return result;
}

HRESULT BorkScreenVideoCapture::BindHardwareEncoder() {
    IMFAttributes *attributes = nullptr;
    HRESULT result = encoder_->GetAttributes(&attributes);
    UINT32 asynchronous = FALSE;
    if (SUCCEEDED(result)) result = attributes->GetUINT32(MF_TRANSFORM_ASYNC, &asynchronous);
    if (SUCCEEDED(result) && asynchronous == FALSE) result = MF_E_TOPO_CODEC_NOT_FOUND;
    if (SUCCEEDED(result)) result = attributes->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE);
    if (SUCCEEDED(result)) result = attributes->SetUINT32(MF_LOW_LATENCY, TRUE);
    bork_release(attributes);
    if (FAILED(result)) return result;

    result = encoder_->ProcessMessage(
        MFT_MESSAGE_SET_D3D_MANAGER,
        reinterpret_cast<ULONG_PTR>(device_manager_));
    if (SUCCEEDED(result)) {
        result = encoder_->QueryInterface(
            IID_IMFMediaEventGenerator,
            reinterpret_cast<void **>(&encoder_events_));
    }
    return result;
}

static HRESULT bork_begin_stream(IMFTransform *transform) {
    HRESULT result = transform->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
    if (SUCCEEDED(result)) result = transform->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    return result;
}

HRESULT BorkScreenVideoCapture::StartEncoder(int32_t *codec) {
    HRESULT result = ConfigureEncoderCodec();
    if (FAILED(result)) return result;
    *codec = format_->codec;
    result = ConfigureEncoderTypes(format_->profile);
    if (FAILED(result) && format_ == &bork_h264) {
        *codec = BORK_SCREEN_VIDEO_CODEC_H264_BASELINE;
        result = ConfigureEncoderTypes(eAVEncH264VProfile_Base);
    }
    if (SUCCEEDED(result)) {
        result = bork_allocate_output_sample(encoder_, max_frame_bytes_, &encoder_output_sample_);
    }
    if (SUCCEEDED(result)) result = bork_begin_stream(encoder_);
    if (SUCCEEDED(result) && encoder_events_) {
        encoder_callback_ = Microsoft::WRL::Make<BorkEncoderEvents>();
        if (!encoder_callback_) return E_OUTOFMEMORY;
        result = encoder_callback_->Start(encoder_events_);
    }
    return result;
}

void BorkScreenVideoCapture::ReleaseEncoder() {
    bork_shutdown_transform(encoder_);
    bork_release(encoder_output_sample_);
    bork_release(codec_api_);
    bork_release(encoder_);
    bork_release(encoder_events_);
    encoder_callback_.Reset();
}

HRESULT BorkScreenVideoCapture::InitializeEncoder(bork_screen_video_info *info) {
    SelectSize(false);
    if (format_ == &bork_h264) return InitializeH264(info);
    // 新编码必须在协商好的尺寸上硬编。失败后由房间层选择下一个共同支持的格式并换流。
    if (info->path & BORK_SCREEN_VIDEO_SOFTWARE) return MF_E_TOPO_CODEC_NOT_FOUND;
    return TryHardwareEncoders(&info->codec);
}

HRESULT BorkScreenVideoCapture::InitializeH264(bork_screen_video_info *info) {
    if (!(info->path & BORK_SCREEN_VIDEO_SOFTWARE)) {
        HRESULT result = TryHardwareEncoders(&info->codec);
        if (SUCCEEDED(result)) return S_OK;
        if (info->fallback_hr == 0) info->fallback_hr = result;
        if (result != MF_E_TOPO_CODEC_NOT_FOUND && (output_width_ > 1920 || output_height_ > 1080)) {
            SelectSize(true);
            if (SUCCEEDED(TryHardwareEncoders(&info->codec))) return S_OK;
        }
    }
    // 软编最高 1080p，使用最低目标帧率，给语音保留 CPU 时间。
    SelectSize(true);
    frame_rate_ = bork_min_video_fps;
    info->path |= BORK_SCREEN_VIDEO_SOFTWARE;
    HRESULT result = CoCreateInstance(CLSID_CMSH264EncoderMFT, nullptr, CLSCTX_INPROC_SERVER,
                                      IID_IMFTransform, reinterpret_cast<void **>(&encoder_));
    if (SUCCEEDED(result)) result = StartEncoder(&info->codec);
    return result;
}

HRESULT BorkScreenVideoCapture::OpenSource(bork_screen_video_info *info) {
    HRESULT result = InitializeRuntime();
    if (SUCCEEDED(result)) result = InitializeEvents();
    if (SUCCEEDED(result)) result = SelectSource(info);
    if (SUCCEEDED(result)) result = InitializeDevice(info);
    if (SUCCEEDED(result)) result = InitializeSource();
    return result;
}

HRESULT BorkScreenVideoCapture::StartTransforms(bork_screen_video_info *info) {
    // 转换器能否处理显存输入决定可用的编码器。编码器的尺寸和帧率决定转换器输出格式。
    HRESULT result = InitializeVideoProcessor(info);
    if (SUCCEEDED(result)) result = InitializeEncoder(info);
    if (SUCCEEDED(result)) result = ConfigureVideoProcessor();
    if (SUCCEEDED(result)) {
        result = bork_allocate_output_sample(video_processor_, 0, &processor_output_sample_);
    }
    if (SUCCEEDED(result)) result = bork_begin_stream(video_processor_);
    transforms_started_ = SUCCEEDED(result);
    return result;
}

HRESULT BorkScreenVideoCapture::Initialize(
    int32_t source_kind, uintptr_t source_handle,
    uint32_t max_frame_bytes, uint32_t max_width, uint32_t max_height,
    bool full_output, uint32_t options, bork_screen_video_info *info) {
    if (info == nullptr || max_frame_bytes == 0 ||
        max_width < 2 || max_height < 2) {
        return E_INVALIDARG;
    }
    max_frame_bytes_ = max_frame_bytes;
    max_output_width_ = max_width & ~1U;
    max_output_height_ = max_height & ~1U;
    full_output_ = full_output;
    source_kind_ = source_kind;
    source_handle_ = source_handle;
    *info = {};
    format_ = bork_encoder_format(options);
    if (!format_) return E_INVALIDARG;
    info->path = options & (BORK_SCREEN_VIDEO_SOFTWARE | BORK_SCREEN_VIDEO_WARP | BORK_SCREEN_VIDEO_DUPLICATION);

    HRESULT result = OpenSource(info);
    if (SUCCEEDED(result)) result = StartTransforms(info);
    if (FAILED(result)) return result;
    if (capture_session_) {
        // 固定采集上限。降到 25 fps 时仍由时间戳选帧，避免刷新周期取整后低于目标。
        bork_set_capture_frame_interval(capture_session_, 10'000'000 / bork_max_video_fps);
        result = capture_session_->StartCapture();
        if (FAILED(result)) return result;
    }

    info->width = output_width_;
    info->height = output_height_;
    info->max_width = max_output_width_;
    info->fps = frame_rate_;
    info->bitrate = Bitrate();
    return S_OK;
}

HMONITOR BorkScreenVideoCapture::CurrentMonitor() const {
    if (source_kind_ == BORK_SCREEN_VIDEO_SOURCE_MONITOR) {
        return reinterpret_cast<HMONITOR>(source_handle_);
    }
    return MonitorFromWindow(
        reinterpret_cast<HWND>(source_handle_), MONITOR_DEFAULTTONEAREST);
}

DXGI_FORMAT BorkScreenVideoCapture::CaptureFormat() const {
    return sdr_white_ > 0 ? DXGI_FORMAT_R16G16B16A16_FLOAT : DXGI_FORMAT_B8G8R8A8_UNORM;
}

bool BorkScreenVideoCapture::UpdateDisplay() {
    HMONITOR monitor = CurrentMonitor();
    // 跨屏时立即切换。用户在同一屏幕切换 HDR 或调节 SDR 亮度时，窗口尺寸不会变化。
    ULONGLONG now = GetTickCount64();
    if (input_monitor_ == monitor && now < next_display_check_) return false;
    input_monitor_ = monitor;
    next_display_check_ = now + 2000;
    float white = bork_monitor_white(monitor);
    if (sdr_white_ == white) return false;
    sdr_white_ = white;
    return true;
}

void BorkScreenVideoCapture::ReleaseFrame(BorkNativeFrame *frame) {
    bork_release(frame->texture);
    bork_release(frame->frame);
    frame->size = {};
    frame->time_hns = 0;
}

HRESULT BorkScreenVideoCapture::OpenFrame(
    BorkDirect3D11CaptureFrame *frame, BorkNativeFrame *value) {
    value->frame = frame;
    HRESULT result = frame->get_ContentSize(&value->size);
    BorkTimeSpan time{};
    if (SUCCEEDED(result)) result = frame->get_SystemRelativeTime(&time);
    value->time_hns = time.Duration;

    IInspectable *surface = nullptr;
    if (SUCCEEDED(result)) result = frame->get_Surface(&surface);
    BorkDxgiInterfaceAccess *access = nullptr;
    if (SUCCEEDED(result)) {
        result = surface->QueryInterface(
            bork_iid_dxgi_access, reinterpret_cast<void **>(&access));
    }
    if (SUCCEEDED(result)) {
        result = access->GetInterface(
            IID_ID3D11Texture2D, reinterpret_cast<void **>(&value->texture));
    }
    bork_release(access);
    bork_release(surface);
    if (FAILED(result)) return result;

    D3D11_TEXTURE2D_DESC description{};
    value->texture->GetDesc(&description);
    if (description.Format != CaptureFormat()) return E_UNEXPECTED;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::TakeLatestFrame(BorkNativeFrame *value) {
    BorkDirect3D11CaptureFrame *latest = nullptr;
    for (;;) {
        BorkDirect3D11CaptureFrame *next = nullptr;
        HRESULT result = frame_pool_->TryGetNextFrame(&next);
        if (FAILED(result)) {
            bork_release(latest);
            return result;
        }
        if (next == nullptr) break;
        bork_release(latest);
        latest = next;
    }
    if (latest == nullptr) return S_FALSE;
    HRESULT result = OpenFrame(latest, value);
    if (FAILED(result)) ReleaseFrame(value);
    return result;
}

HRESULT BorkScreenVideoCapture::RefreshVideoInput(BorkSizeInt32 size, bool resized) {
    if (resized && ShouldPromote(size)) {
        return static_cast<HRESULT>(BORK_SCREEN_VIDEO_READ_RECONFIGURE);
    }
    HRESULT result = frame_pool_->Recreate(winrt_device_, CaptureFormat(), 2, size);
    if (SUCCEEDED(result)) result = ConfigureVideoProcessorInput(size);
    if (SUCCEEDED(result)) {
        input_size_ = size;
        force_key_frame_.store(true, std::memory_order_release);
    }
    return result;
}

bool BorkScreenVideoCapture::ShouldEncode(INT64 time_hns) {
    if (first_time_hns_ < 0) {
        first_time_hns_ = time_hns;
        next_frame_hns_ = time_hns;
    }
    // WGC 的帧时间会在目标时刻前后浮动。以固定节拍推进，避免把略早的帧整帧丢弃。
    if (time_hns + FrameDuration() / 4 < next_frame_hns_) return false;
    if (time_hns - next_frame_hns_ >= FrameDuration()) next_frame_hns_ = time_hns;
    next_frame_hns_ += FrameDuration();
    return true;
}

HRESULT BorkScreenVideoCapture::TakeReadyFrame(
    BorkNativeFrame *frame, bool *found) {
    *found = false;
    HRESULT result = TakeLatestFrame(frame);
    if (result == S_FALSE) {
        // 窗口静止时 WGC 不再交付新帧，只有显式请求关键帧才复用上次画面。
        *found = last_window_frame_ && force_key_frame_.load(std::memory_order_acquire);
        return S_OK;
    }
    if (FAILED(result)) return result;

    // 切换窗口时可能短暂拿不到有效尺寸。S_FALSE 会让读取线程结束整场共享。
    if (frame->size.Width < 2 || frame->size.Height < 2) {
        ReleaseFrame(frame);
        return S_OK;
    }
    bool resized = frame->size.Width != input_size_.Width || frame->size.Height != input_size_.Height;
    if (UpdateDisplay() || resized) {
        last_window_frame_.Reset();
        BorkSizeInt32 size = frame->size;
        ReleaseFrame(frame);
        return RefreshVideoInput(size, resized);
    }
    if (!ShouldEncode(frame->time_hns) && !force_key_frame_.load(std::memory_order_acquire)) {
        ReleaseFrame(frame);
        return S_OK;
    }
    *found = true;
    return S_OK;
}

// Windows 的 steady_clock 和 WGC 的 SystemRelativeTime 都使用 QPC。
static INT64 bork_capture_time_hns() {
    using HundredNanoseconds = std::chrono::duration<INT64, std::ratio<1, 10000000>>;
    return std::chrono::duration_cast<HundredNanoseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count();
}

HRESULT BorkScreenVideoCapture::PollDesktop(BorkNativeFrame *frame, bool *found) {
    if (WaitForSingleObject(stop_event_, 0) == WAIT_OBJECT_0) return S_FALSE;
    // 在限帧时间到达后再取最新画面。提前取帧并丢弃可能漏掉桌面最后一次更新。
    const INT64 now = bork_capture_time_hns();
    if (now < next_frame_hns_) {
        return WaitForProgress(static_cast<DWORD>((next_frame_hns_ - now + 9999) / 10000));
    }
    const bool due = first_time_hns_ >= 0 && now - first_time_hns_ >= next_key_frame_hns_;
    HRESULT result = desktop_.Acquire(
        device_, due || force_key_frame_.load(std::memory_order_acquire), &frame->texture);
    if (result == S_FALSE) return S_OK;
    if (FAILED(result)) return result;
    frame->size = input_size_;
    frame->time_hns = bork_capture_time_hns();
    *found = ShouldEncode(frame->time_hns);
    return S_OK;
}

HRESULT BorkScreenVideoCapture::PollFrame(
    BorkNativeFrame *frame, bool *found) {
    *found = false;
    if (desktop_.Adapter()) return PollDesktop(frame, found);
    bool ready = false;
    HRESULT result = WaitForProgress(INFINITE, &ready);
    return ready ? TakeReadyFrame(frame, found) : result;
}

HRESULT BorkScreenVideoCapture::MakeInputSample(
    BorkNativeFrame *frame, IMFSample **sample) {
    ID3D11Texture2D *texture = frame->texture;
    if (sdr_white_ > 0) {
        HRESULT result = tone_mapper_.Convert(device_, texture, &texture);
        if (FAILED(result)) return result;
    }
    IMFMediaBuffer *buffer = nullptr;
    HRESULT result = MFCreateDXGISurfaceBuffer(
        IID_ID3D11Texture2D, texture, 0, FALSE, &buffer);
    IMFSample *value = nullptr;
    if (SUCCEEDED(result)) result = MFCreateSample(&value);
    if (SUCCEEDED(result)) result = value->AddBuffer(buffer);
    LONGLONG time = frame->time_hns - first_time_hns_;
    if (SUCCEEDED(result)) result = value->SetSampleTime(time);
    if (SUCCEEDED(result)) result = value->SetSampleDuration(FrameDuration());
    bork_release(buffer);
    if (FAILED(result)) {
        bork_release(value);
        return result;
    }
    *sample = value;
    return S_OK;
}

static HRESULT bork_prepare_output(IMFSample *sample, MFT_OUTPUT_DATA_BUFFER *output);

HRESULT BorkScreenVideoCapture::ProcessVideoProcessor(
    IMFSample *input, IMFSample **output) {
    HRESULT result = video_processor_->ProcessInput(0, input, 0);
    MFT_OUTPUT_DATA_BUFFER data{};
    if (SUCCEEDED(result)) result = bork_prepare_output(processor_output_sample_, &data);
    DWORD status = 0;
    if (SUCCEEDED(result)) {
        result = video_processor_->ProcessOutput(0, 1, &data, &status);
    }
    bork_release(data.pEvents);
    if (FAILED(result)) {
        bork_release(data.pSample);
        return result;
    }
    if (data.pSample == nullptr) return E_UNEXPECTED;
    LONGLONG time = 0;
    LONGLONG duration = 0;
    result = input->GetSampleTime(&time);
    if (SUCCEEDED(result)) result = input->GetSampleDuration(&duration);
    if (SUCCEEDED(result)) result = data.pSample->SetSampleTime(time);
    if (SUCCEEDED(result)) result = data.pSample->SetSampleDuration(duration);
    if (FAILED(result)) {
        bork_release(data.pSample);
        return result;
    }
    *output = data.pSample;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::PumpEncoderEvents() {
    for (;;) {
        MediaEventType type;
        HRESULT result = encoder_callback_->Take(encoder_events_, &type);
        if (result == S_FALSE) return S_OK;
        if (FAILED(result)) return result;
        if (type == MEError) return E_FAIL;
        if (type == METransformNeedInput) ++encoder_need_input_;
        if (type == METransformHaveOutput) ++encoder_have_output_;
    }
}

HRESULT BorkScreenVideoCapture::WaitForProgress(DWORD timeout, bool *frame_ready) {
    HANDLE events[4] = {stop_event_, closed_event_};
    DWORD count = 2;
    if (encoder_callback_) events[count++] = encoder_callback_->Ready();
    // 编码器还不能接收输入时保留帧通知，避免反复被新画面唤醒。
    if (frame_ready) events[count++] = frame_event_;
    // WGC 的 Closed 回调可能通过采集线程的窗口消息投递。
    DWORD wait = MsgWaitForMultipleObjectsEx(
        count, events, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    if (wait == WAIT_OBJECT_0 + count) {
        MSG msg;
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) DispatchMessageW(&msg);
        return S_OK;
    }
    if (wait == WAIT_OBJECT_0) return S_FALSE;
    if (wait == WAIT_OBJECT_0 + 1) return HRESULT_FROM_WIN32(ERROR_HANDLE_EOF);
    if (wait == WAIT_FAILED) return bork_hresult_from_last_error();
    if (frame_ready) *frame_ready = wait == WAIT_OBJECT_0 + count - 1;
    return S_OK;
}

static HRESULT bork_prepare_output(IMFSample *sample, MFT_OUTPUT_DATA_BUFFER *output) {
    *output = {};
    output->dwStreamID = 0;
    if (sample == nullptr) return S_OK;

    sample->DeleteAllItems();
    IMFMediaBuffer *buffer = nullptr;
    HRESULT result = sample->GetBufferByIndex(0, &buffer);
    if (SUCCEEDED(result)) result = buffer->SetCurrentLength(0);
    bork_release(buffer);
    if (FAILED(result)) return result;
    sample->AddRef();
    output->pSample = sample;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::RequestEncoderKeyFrame(IMFSample *input) {
    LONGLONG time = 0;
    HRESULT result = input->GetSampleTime(&time);
    if (FAILED(result)) return result;
    bool requested = force_key_frame_.exchange(false, std::memory_order_acq_rel);
    if (!requested && time < next_key_frame_hns_) return S_OK;

    // GOP size is only a driver hint. Request a key frame ourselves at least
    // every two seconds so a viewer can recover after losing video data.
    VARIANT force;
    VariantInit(&force);
    force.vt = VT_UI4;
    force.ulVal = 1;
    result = codec_api_->SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &force);
    if (result == S_FALSE && format_ != &bork_h264) return MF_E_INVALIDREQUEST;
    if (SUCCEEDED(result)) next_key_frame_hns_ = time + bork_key_frame_interval_hns;
    return result;
}

HRESULT BorkScreenVideoCapture::SubmitEncoderInput(IMFSample *input) {
    HRESULT result = RequestEncoderKeyFrame(input);
    if (SUCCEEDED(result)) result = encoder_->ProcessInput(0, input, 0);
    if (SUCCEEDED(result) && encoder_events_) --encoder_need_input_;
    return result;
}

HRESULT BorkScreenVideoCapture::TakeEncoderOutput(
    bork_screen_video_frame *output) {
    MFT_OUTPUT_DATA_BUFFER data{};
    HRESULT result = bork_prepare_output(encoder_output_sample_, &data);
    DWORD status = 0;
    if (SUCCEEDED(result)) result = encoder_->ProcessOutput(0, 1, &data, &status);
    bork_release(data.pEvents);
    if (FAILED(result)) {
        bork_release(data.pSample);
        return result;
    }
    if (data.pSample == nullptr) return E_UNEXPECTED;
    if (encoder_events_) --encoder_have_output_;
    result = ReadEncoderOutput(data.pSample, output);
    bork_release(data.pSample);
    return result;
}

static bool bork_annex_b_start(const uint8_t *data, size_t size) {
    if (size >= 3 && data[0] == 0 && data[1] == 0 && data[2] == 1) return true;
    return size >= 4 && data[0] == 0 && data[1] == 0 &&
        data[2] == 0 && data[3] == 1;
}

struct BorkAnnexBHeader {
    std::bitset<64> types;
    size_t after_aud = 0; // 参数集应跟在访问单元分隔符之后。

    bool Complete(bool hevc) const {
        // HEVC 要求 VPS、SPS、PPS。H.264 只需要 SPS、PPS。
        return hevc ? types[32] && types[33] && types[34] : types[7] && types[8];
    }
};

// 只需识别首个图像分片和它前面的参数集，不扫描后面的大段压缩像素。
static BorkAnnexBHeader bork_annex_b_header(const std::vector<uint8_t> &bytes, bool hevc) {
    BorkAnnexBHeader header;
    if (!bork_annex_b_start(bytes.data(), bytes.size())) return header;
    for (size_t i = 2; i + 1 < bytes.size(); ++i) {
        if (bytes[i] != 1 || bytes[i - 1] || bytes[i - 2]) continue;
        if (header.types[hevc ? 35 : 9] && !header.after_aud) {
            header.after_aud = i >= 3 && bytes[i - 3] == 0 ? i - 3 : i - 2;
        }
        const auto type = hevc ? (bytes[i + 1] >> 1) & 63 : bytes[i + 1] & 31;
        header.types.set(type);
        if (hevc ? type <= 31 : (type >= 1 && type <= 5)) break;
    }
    return header;
}

HRESULT BorkScreenVideoCapture::RefreshSequenceHeader() {
    IMFMediaType *type = nullptr;
    HRESULT result = encoder_->GetOutputCurrentType(0, &type);
    UINT32 size = 0;
    if (SUCCEEDED(result)) result = type->GetBlobSize(MF_MT_MPEG_SEQUENCE_HEADER, &size);
    std::vector<uint8_t> header(size);
    UINT32 written = 0;
    if (SUCCEEDED(result)) {
        result = type->GetBlob(
            MF_MT_MPEG_SEQUENCE_HEADER, header.data(), size, &written);
    }
    bork_release(type);
    if (FAILED(result)) return result;
    header.resize(written);
    const bool hevc = format_ == &bork_hevc;
    if (!bork_annex_b_header(header, hevc).Complete(hevc)) return MF_E_INVALIDMEDIATYPE;
    sequence_header_ = std::move(header);
    return S_OK;
}

HRESULT BorkScreenVideoCapture::PrepareAnnexB(bool *key_frame) {
    const bool hevc = format_ == &bork_hevc;
    const auto header = bork_annex_b_header(encoded_frame_, hevc);
    const auto &types = header.types;
    if (types.none()) return MF_E_INVALIDMEDIATYPE;
    // HEVC 可从 IDR 或 CRA 起播。H.264 保留系统标记的独立画面。
    *key_frame = hevc ? types[19] || types[20] || types[21] : *key_frame || types[5];
    if (!*key_frame || header.Complete(hevc)) return S_OK;
    if (sequence_header_.empty()) {
        HRESULT result = RefreshSequenceHeader();
        if (FAILED(result)) return result;
    }
    encoded_frame_.insert(encoded_frame_.begin() + header.after_aud,
                          sequence_header_.begin(), sequence_header_.end());
    return S_OK;
}

// AV1 low-overhead 格式中每个 OBU 自带 LEB128 长度，最多八字节。
static bool bork_obu_size(const std::vector<uint8_t> &bytes, size_t &offset, size_t &size) {
    uint64_t length = 0;
    for (int shift = 0; shift < 56 && offset < bytes.size(); shift += 7) {
        const uint8_t b = bytes[offset++];
        length |= static_cast<uint64_t>(b & 127) << shift;
        if (b & 128) continue;
        if (length > bytes.size() - offset) return false;
        size = static_cast<size_t>(length);
        return true;
    }
    return false;
}

struct BorkObu {
    size_t start = 0;
    size_t body = 0;
    size_t end = 0;
    int type = 0;

    bool Next(const std::vector<uint8_t> &bytes) {
        start = end;
        const uint8_t header = bytes[start];
        // forbidden_bit 和保留位必须为零，obu_has_size_field 必须置位。
        if ((header & 0x83) != 2) return false;
        type = (header >> 3) & 15;
        body = start + ((header & 4) ? 2 : 1);
        size_t size = 0;
        if (!bork_obu_size(bytes, body, size)) return false;
        end = body + size;
        return true;
    }
};

HRESULT BorkScreenVideoCapture::PrepareAV1(bool *key_frame) {
    auto &bytes = encoded_frame_;
    size_t insert = 0;
    bool sequence = false;
    BorkObu obu;
    while (obu.end < bytes.size() && obu.Next(bytes)) {
        switch (obu.type) {
        case 1: // OBU_SEQUENCE_HEADER
            if (obu.body == obu.end) return MF_E_INVALIDMEDIATYPE;
            sequence_header_.assign(bytes.begin() + obu.start, bytes.begin() + obu.end);
            sequence = true;
            break;
        case 2: // OBU_TEMPORAL_DELIMITER
            insert = obu.end;
            break;
        case 3: // OBU_FRAME_HEADER
        case 6: // OBU_FRAME
            if (obu.body == obu.end) return MF_E_INVALIDMEDIATYPE;
            // 连续视频的帧头以 show_existing_frame、frame_type、show_frame 开始。
            *key_frame = (bytes[obu.body] & 0xf0) == 0x10;
            if (!*key_frame || sequence) return S_OK;
            if (sequence_header_.empty()) return MF_E_INVALIDMEDIATYPE;
            bytes.insert(bytes.begin() + insert, sequence_header_.begin(), sequence_header_.end());
            return S_OK;
        }
    }
    return MF_E_INVALIDMEDIATYPE;
}

HRESULT BorkScreenVideoCapture::CopyEncodedBytes(
    IMFSample *sample, bool *key_frame) {
    IMFMediaBuffer *buffer = nullptr;
    HRESULT result = sample->ConvertToContiguousBuffer(&buffer);
    BYTE *bytes = nullptr;
    DWORD size = 0;
    if (SUCCEEDED(result)) result = buffer->Lock(&bytes, nullptr, &size);
    bool locked = SUCCEEDED(result);
    encoded_frame_.clear();
    if (locked && size != 0) encoded_frame_.assign(bytes, bytes + size);
    if (locked) buffer->Unlock();
    bork_release(buffer);
    if (FAILED(result)) return result;
    return format_ == &bork_av1 ? PrepareAV1(key_frame) : PrepareAnnexB(key_frame);
}

HRESULT BorkScreenVideoCapture::ReadEncoderOutput(
    IMFSample *sample, bork_screen_video_frame *output) {
    UINT32 clean_point = FALSE;
    sample->GetUINT32(MFSampleExtension_CleanPoint, &clean_point);
    bool key_frame = clean_point != FALSE;
    HRESULT result = CopyEncodedBytes(sample, &key_frame);
    if (FAILED(result)) return result;

    LONGLONG time = 0;
    result = sample->GetSampleTime(&time);
    if (FAILED(result)) return result;
    if (time < 0) return E_UNEXPECTED;
    output->data = encoded_frame_.data();
    output->length = static_cast<UINT32>(encoded_frame_.size());
    output->display_width = display_width_;
    output->display_height = display_height_;
    output->timestamp_us = static_cast<UINT64>(time / 10);
    output->duration_us = static_cast<UINT32>(FrameDuration() / 10);
    output->key_frame = key_frame ? 1 : 0;
    return S_OK;
}

HRESULT BorkScreenVideoCapture::RepeatWindowFrame() {
    // 共享缓冲区，单独设置时间戳。异步编码器可能仍持有原始样本。
    Microsoft::WRL::ComPtr<IMFMediaBuffer> buffer;
    Microsoft::WRL::ComPtr<IMFSample> sample;
    HRESULT result = last_window_frame_->GetBufferByIndex(0, &buffer);
    if (SUCCEEDED(result)) result = MFCreateSample(&sample);
    if (SUCCEEDED(result)) result = sample->AddBuffer(buffer.Get());
    if (SUCCEEDED(result)) result = sample->SetSampleTime(bork_capture_time_hns() - first_time_hns_);
    if (SUCCEEDED(result)) result = sample->SetSampleDuration(FrameDuration());
    return FAILED(result) ? result : SubmitEncoderInput(sample.Get());
}

HRESULT BorkScreenVideoCapture::SubmitFrame(BorkNativeFrame *frame) {
    if (!frame->texture) return RepeatWindowFrame();
    last_window_frame_.Reset();
    Microsoft::WRL::ComPtr<IMFSample> input;
    HRESULT result = MakeInputSample(frame, &input);
    if (result != S_OK) return result;
    Microsoft::WRL::ComPtr<IMFSample> converted;
    result = ProcessVideoProcessor(input.Get(), &converted);
    if (result != S_OK) return result;
    result = SubmitEncoderInput(converted.Get());
    if (SUCCEEDED(result) && !desktop_.Adapter()) last_window_frame_.Swap(converted);
    return result;
}

static HRESULT bork_retry_encoder(bork_screen_video_frame *output, HRESULT error) {
    output->error_hr = error;
    return BORK_SCREEN_VIDEO_READ_RETRY_ENCODER;
}

HRESULT BorkScreenVideoCapture::PumpHardwareEncoder(
    bork_screen_video_frame *output, bool *produced) {
    // 异步硬编可以先要求多帧输入。输入和输出事件单独计数。
    HRESULT result = PumpEncoderEvents();
    if (FAILED(result)) return bork_retry_encoder(output, result);
    if (encoder_have_output_) {
        result = TakeEncoderOutput(output);
        if (FAILED(result)) return bork_retry_encoder(output, result);
        *produced = true;
        return S_OK;
    }
    return encoder_need_input_ ? S_OK : WaitForProgress(INFINITE);
}

HRESULT BorkScreenVideoCapture::PumpOnce(
    bork_screen_video_frame *output, bool *produced) {
    *produced = false;
    if (encoder_events_) {
        HRESULT result = PumpHardwareEncoder(output, produced);
        if (result != S_OK || *produced || !encoder_need_input_) return result;
    }
    BorkNativeFrame frame;
    bool found = false;
    HRESULT result = PollFrame(&frame, &found);
    if (result != S_OK || !found) return result;
    result = SubmitFrame(&frame);
    ReleaseFrame(&frame);
    if (encoder_events_) return FAILED(result) ? bork_retry_encoder(output, result) : result;
    if (FAILED(result)) return result;
    result = TakeEncoderOutput(output);
    if (result == MF_E_TRANSFORM_NEED_MORE_INPUT) return S_OK;
    *produced = SUCCEEDED(result);
    return result;
}

HRESULT BorkScreenVideoCapture::Read(bork_screen_video_frame *frame) {
    if (frame == nullptr) return E_INVALIDARG;
    *frame = {};
    for (;;) {
        bool produced = false;
        HRESULT result = PumpOnce(frame, &produced);
        if (result != S_OK || produced) return result;
    }
}

HRESULT BorkScreenVideoCapture::ForceKeyFrame() {
    force_key_frame_.store(true, std::memory_order_release);
    return SetEvent(frame_event_) ? S_OK : bork_hresult_from_last_error();
}

HRESULT BorkScreenVideoCapture::SetVideoLimit(UINT32 bitrate) {
    // 只在采集线程调节。驱动不支持动态码率时，仍按时间戳限帧，保留当前编码器和参考帧。
    congested_ = bitrate != 0;
    const UINT32 target = congested_ ? std::min(bitrate, Bitrate()) : Bitrate();
    return bork_try_set_codec_uint32(codec_api_, CODECAPI_AVEncCommonMeanBitRate, target);
}

HRESULT BorkScreenVideoCapture::Stop() {
    if (stop_event_ == nullptr) return S_OK;
    return SetEvent(stop_event_) ? S_OK : bork_hresult_from_last_error();
}

BorkScreenVideoCapture::~BorkScreenVideoCapture() {
    if (frame_pool_ != nullptr && frame_token_.value != 0) {
        frame_pool_->remove_FrameArrived(frame_token_);
    }
    if (capture_item_ != nullptr && closed_token_.value != 0) {
        capture_item_->remove_Closed(closed_token_);
    }
    bork_close_winrt(capture_session_);
    bork_close_winrt(frame_pool_);
    bork_release(capture_session_);
    bork_release(frame_pool_);
    bork_release(capture_item_);
    bork_release(winrt_device_);

    if (transforms_started_ && encoder_ != nullptr) {
        encoder_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        encoder_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
    }
    if (transforms_started_ && video_processor_ != nullptr) {
        video_processor_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        video_processor_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
    }
    ReleaseEncoder();
    last_window_frame_.Reset();
    bork_release(processor_output_sample_);
    bork_release(video_processor_control_);
    bork_release(video_processor_);

    desktop_ = {};
    bork_release(device_manager_);
    bork_release(device_);
    if (frame_handler_ != nullptr) frame_handler_->Release();
    else if (frame_event_ != nullptr) CloseHandle(frame_event_);
    if (closed_handler_ != nullptr) closed_handler_->Release();
    else if (closed_event_ != nullptr) CloseHandle(closed_event_);
    if (stop_event_ != nullptr) CloseHandle(stop_event_);
    if (mf_started_) MFShutdown();
    if (ro_initialized_) RoUninitialize();
}

extern "C" bork_screen_video_capture *bork_screen_video_capture_start(
    int32_t source_kind, uintptr_t source_handle, uint32_t max_frame_bytes,
    uint32_t max_width, uint32_t max_height, int32_t full_output, uint32_t options,
    bork_screen_video_info *info_out, int32_t *result_out) {
    if (result_out == nullptr) return nullptr;
    BorkScreenVideoCapture *capture = new (std::nothrow) BorkScreenVideoCapture();
    if (capture == nullptr) {
        *result_out = static_cast<int32_t>(E_OUTOFMEMORY);
        return nullptr;
    }
    HRESULT result = capture->Initialize(
        source_kind, source_handle, max_frame_bytes,
        max_width, max_height, full_output != 0, options, info_out);
    if (FAILED(result)) {
        delete capture;
        capture = nullptr;
    }
    *result_out = static_cast<int32_t>(result);
    return capture;
}

extern "C" int32_t bork_screen_video_capture_read(
    bork_screen_video_capture *capture, bork_screen_video_frame *frame_out) {
    if (capture == nullptr) return static_cast<int32_t>(E_INVALIDARG);
    return static_cast<int32_t>(capture->Read(frame_out));
}

extern "C" int32_t bork_screen_video_capture_force_key_frame(
    bork_screen_video_capture *capture) {
    if (capture == nullptr) return static_cast<int32_t>(E_INVALIDARG);
    return static_cast<int32_t>(capture->ForceKeyFrame());
}

extern "C" int32_t bork_screen_video_capture_stop(
    bork_screen_video_capture *capture) {
    if (capture == nullptr) return static_cast<int32_t>(S_OK);
    return static_cast<int32_t>(capture->Stop());
}

extern "C" int32_t bork_screen_video_capture_set_limit(
    bork_screen_video_capture *capture, uint32_t bitrate) {
    if (capture == nullptr) return static_cast<int32_t>(E_INVALIDARG);
    return static_cast<int32_t>(capture->SetVideoLimit(bitrate));
}

extern "C" void bork_screen_video_capture_destroy(
    bork_screen_video_capture *capture) {
    delete capture;
}
