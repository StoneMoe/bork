#pragma once

#include <d3d11.h>
#include <dxgi1_6.h>
#include <wrl/client.h>

// 只供缺少 WGC 的显示器共享使用。Desktop Duplication 必须用显示器所在的适配器创建设备。
class BorkDesktopDuplication {
    template <typename T> using Ptr = Microsoft::WRL::ComPtr<T>;
    Ptr<IDXGIAdapter1> adapter_;
    Ptr<IDXGIOutput1> output_;
    Ptr<IDXGIOutputDuplication> stream_;
    Ptr<ID3D11Texture2D> last_;

    HRESULT MatchMonitor(HMONITOR monitor) {
        for (UINT i = 0;; ++i) {
            Ptr<IDXGIOutput> output;
            HRESULT result = adapter_->EnumOutputs(i, &output);
            if (FAILED(result)) return result;
            DXGI_OUTPUT_DESC desc{};
            if (FAILED(output->GetDesc(&desc)) || !desc.AttachedToDesktop || desc.Monitor != monitor) continue;
            // 旋转显示器的桌面纹理未旋转，不能直接作为正向画面发送。
            if (desc.Rotation != DXGI_MODE_ROTATION_IDENTITY) return DXGI_ERROR_UNSUPPORTED;
            return output.As(&output_);
        }
    }

    HRESULT CopyDesktop(ID3D11Device *device, IDXGIResource *resource) {
        Ptr<ID3D11Texture2D> texture;
        HRESULT result = resource->QueryInterface(IID_PPV_ARGS(&texture));
        if (FAILED(result)) return result;
        if (!last_) {
            D3D11_TEXTURE2D_DESC desc{};
            texture->GetDesc(&desc);
            desc.Usage = D3D11_USAGE_DEFAULT;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            desc.MiscFlags = desc.CPUAccessFlags = 0;
            result = device->CreateTexture2D(&desc, nullptr, &last_);
            if (FAILED(result)) return result;
        }
        // ReleaseFrame 后不能再引用系统纹理。保留一帧供静止桌面响应新观看者的关键帧请求。
        Ptr<ID3D11DeviceContext> context;
        device->GetImmediateContext(&context);
        context->CopyResource(last_.Get(), texture.Get());
        return S_OK;
    }

    HRESULT Update(ID3D11Device *device, DWORD timeout) {
        DXGI_OUTDUPL_FRAME_INFO info{};
        Ptr<IDXGIResource> resource;
        HRESULT result = stream_->AcquireNextFrame(timeout, &info, &resource);
        if (result == DXGI_ERROR_WAIT_TIMEOUT) return S_FALSE;
        if (FAILED(result)) return result;
        // 只有指针变化时，系统也会通知。桌面像素没有变化，无需再次复制。
        result = info.LastPresentTime.QuadPart ? CopyDesktop(device, resource.Get()) : S_FALSE;
        HRESULT released = stream_->ReleaseFrame();
        return FAILED(released) ? released : result;
    }

public:
    IDXGIAdapter1 *Adapter() const { return adapter_.Get(); }

    HRESULT Select(HMONITOR monitor) {
        if (!monitor) return E_INVALIDARG;
        Ptr<IDXGIFactory1> factory;
        HRESULT result = CreateDXGIFactory1(IID_PPV_ARGS(&factory));
        if (FAILED(result)) return result;
        for (UINT i = 0;; ++i) {
            result = factory->EnumAdapters1(i, &adapter_);
            if (FAILED(result)) return result;
            result = MatchMonitor(monitor);
            if (result != DXGI_ERROR_NOT_FOUND) return result;
        }
    }

    HRESULT Start(ID3D11Device *device, DXGI_FORMAT format, INT32 *width, INT32 *height) {
        HRESULT result;
        if (format == DXGI_FORMAT_B8G8R8A8_UNORM) {
            result = output_->DuplicateOutput(device, &stream_);
        } else {
            Ptr<IDXGIOutput5> hdr;
            result = output_.As(&hdr);
            const DXGI_FORMAT formats[] = {format, DXGI_FORMAT_B8G8R8A8_UNORM};
            if (SUCCEEDED(result)) {
                result = hdr->DuplicateOutput1(device, 0, ARRAYSIZE(formats), formats, &stream_);
            }
        }
        if (FAILED(result)) return result;
        DXGI_OUTDUPL_DESC desc{};
        stream_->GetDesc(&desc);
        if (desc.ModeDesc.Format != format) return DXGI_ERROR_UNSUPPORTED;
        *width = static_cast<INT32>(desc.ModeDesc.Width);
        *height = static_cast<INT32>(desc.ModeDesc.Height);
        return S_OK;
    }

    HRESULT Acquire(ID3D11Device *device, bool force, ID3D11Texture2D **texture) {
        // DXGI 取帧不能中途取消。静止时限制停止延迟，有缓存可补关键帧时直接取最新画面。
        HRESULT result = Update(device, force && last_ ? 0 : 16);
        if (FAILED(result)) return result;
        if (result == S_FALSE && (!force || !last_)) return S_FALSE;
        return last_.CopyTo(texture);
    }
};
