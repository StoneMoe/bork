#pragma once

#include <d3d11.h>
#include <d3dcompiler.h>
#include <wrl/client.h>
#include <vector>

// 只有 HDR 桌面会按用户的 SDR 内容亮度缩放普通窗口。显示器峰值与此无关。
// 返回 scRGB 中的 SDR 白电平，0 表示直接采集 SDR。
static float bork_sdr_white(const DISPLAYCONFIG_PATH_TARGET_INFO &target) {
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO color{};
    color.header = {DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    sizeof(color), target.adapterId, target.id};
    if (DisplayConfigGetDeviceInfo(&color.header) != ERROR_SUCCESS ||
        !color.advancedColorEnabled || color.wideColorEnforced) return 0;

    DISPLAYCONFIG_SDR_WHITE_LEVEL white{};
    white.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    sizeof(white), target.adapterId, target.id};
    if (DisplayConfigGetDeviceInfo(&white.header) != ERROR_SUCCESS ||
        white.SDRWhiteLevel == 0) return 1.0f;
    // Windows 和 scRGB 均以 80 nit 为基准，系统报告的倍数放大了 1000 倍。
    return white.SDRWhiteLevel / 1000.0f;
}

static float bork_monitor_white(HMONITOR monitor) {
    MONITORINFOEXW info{};
    info.cbSize = sizeof(info);
    if (!GetMonitorInfoW(monitor, &info)) return 0;
    UINT32 paths = 0, modes = 0;
    if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &paths, &modes) != ERROR_SUCCESS) return 0;
    std::vector<DISPLAYCONFIG_PATH_INFO> path(paths);
    std::vector<DISPLAYCONFIG_MODE_INFO> mode(modes);
    if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &paths, path.data(),
                           &modes, mode.data(), nullptr) != ERROR_SUCCESS) return 0;
    for (UINT32 i = 0; i < paths; ++i) {
        const auto &source = path[i].sourceInfo;
        DISPLAYCONFIG_SOURCE_DEVICE_NAME name{};
        name.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                       sizeof(name), source.adapterId, source.id};
        if (DisplayConfigGetDeviceInfo(&name.header) == ERROR_SUCCESS &&
            wcscmp(name.viewGdiDeviceName, info.szDevice) == 0) {
            return bork_sdr_white(path[i].targetInfo);
        }
    }
    return 0;
}

// 将 WGC 的线性 scRGB 先还原到 SDR 白电平。保留暗部和中间调，从 75% 开始
// 平滑压缩高光。三个通道按同一比例缩放，避免逐通道截断导致高光变色。
static constexpr char bork_hdr_shader[] = R"(
Texture2D<float4> source : register(t0);
cbuffer Display : register(b0) { float white; };

float4 vertex(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

float4 tone_map(float4 pos : SV_Position) : SV_Target {
    float3 rgb = max(source.Load(int3(pos.xy, 0)).rgb / white, 0.0);
    float peak = max(rgb.r, max(rgb.g, rgb.b));
    if (peak > 0.75) {
        float high = peak - 0.75;
        rgb *= (0.75 + high / (1.0 + 4.0 * high)) / peak;
    }
    float3 srgb = lerp(rgb * 12.92, 1.055 * pow(rgb, 1.0 / 2.4) - 0.055,
                       step(0.0031308, rgb));
    return float4(srgb, 1.0);
}
)";

class BorkToneMapper {
    template<typename T> using Ptr = Microsoft::WRL::ComPtr<T>;
    Ptr<ID3D11VertexShader> vertex_;
    Ptr<ID3D11PixelShader> pixel_;
    Ptr<ID3D11Buffer> display_;
    Ptr<ID3D11Texture2D> texture_;
    Ptr<ID3D11RenderTargetView> target_;
    Ptr<ID3D11DeviceContext> commands_;
    D3D11_VIEWPORT viewport_{};

    HRESULT Initialize(ID3D11Device *device) {
        Ptr<ID3DBlob> code;
        HRESULT result = D3DCompile(bork_hdr_shader, sizeof(bork_hdr_shader) - 1,
            nullptr, nullptr, nullptr, "vertex", "vs_5_0", 0, 0, &code, nullptr);
        if (SUCCEEDED(result)) result = device->CreateVertexShader(
            code->GetBufferPointer(), code->GetBufferSize(), nullptr, &vertex_);
        if (SUCCEEDED(result)) result = D3DCompile(bork_hdr_shader, sizeof(bork_hdr_shader) - 1,
            nullptr, nullptr, nullptr, "tone_map", "ps_5_0", 0, 0, &code, nullptr);
        if (SUCCEEDED(result)) result = device->CreatePixelShader(
            code->GetBufferPointer(), code->GetBufferSize(), nullptr, &pixel_);
        if (SUCCEEDED(result)) result = device->CreateDeferredContext(0, &commands_);
        return result;
    }

public:
    HRESULT Configure(ID3D11Device *device, UINT width, UINT height, float white) {
        if (!commands_) {
            HRESULT result = Initialize(device);
            if (FAILED(result)) return result;
        }
        const float values[4] = {white};
        D3D11_BUFFER_DESC buffer{sizeof(values), D3D11_USAGE_IMMUTABLE, D3D11_BIND_CONSTANT_BUFFER};
        D3D11_SUBRESOURCE_DATA data{values};
        HRESULT result = device->CreateBuffer(&buffer, &data, &display_);
        if (FAILED(result)) return result;

        viewport_ = {0, 0, static_cast<float>(width), static_cast<float>(height), 0, 1};
        D3D11_TEXTURE2D_DESC desc{};
        desc.Width = width;
        desc.Height = height;
        desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
        desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        result = device->CreateTexture2D(&desc, nullptr, &texture_);
        if (FAILED(result)) return result;
        return device->CreateRenderTargetView(texture_.Get(), nullptr, &target_);
    }

    HRESULT Convert(ID3D11Device *device, ID3D11Texture2D *source, ID3D11Texture2D **output) {
        Ptr<ID3D11ShaderResourceView> input;
        HRESULT result = device->CreateShaderResourceView(source, nullptr, &input);
        if (FAILED(result)) return result;
        // 编码器也会用同一设备。单独录制绘制命令，提交后还原即时上下文状态。
        commands_->OMSetRenderTargets(1, target_.GetAddressOf(), nullptr);
        commands_->RSSetViewports(1, &viewport_);
        commands_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        commands_->VSSetShader(vertex_.Get(), nullptr, 0);
        commands_->PSSetShader(pixel_.Get(), nullptr, 0);
        commands_->PSSetConstantBuffers(0, 1, display_.GetAddressOf());
        commands_->PSSetShaderResources(0, 1, input.GetAddressOf());
        commands_->Draw(3, 0);
        Ptr<ID3D11CommandList> list;
        result = commands_->FinishCommandList(FALSE, &list);
        if (FAILED(result)) return result;
        Ptr<ID3D11DeviceContext> context;
        device->GetImmediateContext(&context);
        context->ExecuteCommandList(list.Get(), TRUE);
        *output = texture_.Get();
        return S_OK;
    }
};
