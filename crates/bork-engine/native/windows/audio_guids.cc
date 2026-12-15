// Windows SDK 只在 C++ 接口声明中提供这三个 UUID。通过 C 符号供 WASAPI 采集模块使用。
#include <windows.h>
#include <audioclient.h>
#include <mmdeviceapi.h>

extern "C" const IID IID_IAudioClient = __uuidof(IAudioClient);
extern "C" const IID IID_IAudioCaptureClient = __uuidof(IAudioCaptureClient);
extern "C" const IID IID_IActivateAudioInterfaceCompletionHandler = __uuidof(IActivateAudioInterfaceCompletionHandler);
