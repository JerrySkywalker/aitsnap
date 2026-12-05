// SPDX-License-Identifier: Apache-2.0
#pragma once

#define NOMINMAX
#include <windows.h>
#include <string>

namespace word_process {
class SessionGate {
public:
    HRESULT acquire();
    ~SessionGate();

private:
    HANDLE mutex_{};
    bool acquired_{};
};

class PrivateDesktop {
public:
    HRESULT create(const wchar_t* nonce);
    ~PrivateDesktop();

    HDESK get() const { return desktop_; }
    const std::wstring& name() const { return name_; }

private:
    HDESK original_{};
    HDESK desktop_{};
    std::wstring name_;
};

class WordChild {
public:
    HRESULT start(const PrivateDesktop& desktop, const wchar_t* job_name, const wchar_t* seed);
    HRESULT model_window(const PrivateDesktop& desktop, HWND& window) const;
    bool owns(HWND window) const;
    bool wait_for_exit(DWORD milliseconds) const;
    ~WordChild();

private:
    HANDLE process_{};
    DWORD pid_{};
};
}
