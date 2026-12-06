// SPDX-License-Identifier: Apache-2.0
#include "word_process.h"

#include <array>
#include <tlhelp32.h>
#include <wincrypt.h>
#include <wintrust.h>
#include <softpub.h>

namespace word_process {
namespace {
class Handle {
public:
    explicit Handle(HANDLE value) : value_(value) {}
    ~Handle() {
        if (value_ && value_ != INVALID_HANDLE_VALUE) CloseHandle(value_);
    }
    HANDLE get() const { return value_; }
    explicit operator bool() const { return value_ && value_ != INVALID_HANDLE_VALUE; }

private:
    HANDLE value_;
};

HRESULT from_last_error() {
    const DWORD error = GetLastError();
    return error ? HRESULT_FROM_WIN32(error) : E_FAIL;
}

bool equals(const wchar_t* left, const wchar_t* right) {
    return CompareStringOrdinal(left, -1, right, -1, TRUE) == CSTR_EQUAL;
}

HRESULT word_running(bool& found) {
    DWORD current_session{};
    if (!ProcessIdToSessionId(GetCurrentProcessId(), &current_session)) return from_last_error();
    const Handle processes(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
    if (!processes) return from_last_error();
    PROCESSENTRY32W entry{};
    entry.dwSize = sizeof(entry);
    auto next = Process32FirstW(processes.get(), &entry);
    while (next) {
        if (equals(entry.szExeFile, L"WINWORD.EXE")) {
            DWORD session{};
            if (!ProcessIdToSessionId(entry.th32ProcessID, &session) || current_session == session) {
                found = true;
                return S_OK;
            }
        }
        next = Process32NextW(processes.get(), &entry);
    }
    const DWORD error = GetLastError();
    return error == ERROR_NO_MORE_FILES ? S_OK : HRESULT_FROM_WIN32(error);
}

HRESULT registered_image(std::wstring& path) {
    constexpr wchar_t key[] =
        L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\WINWORD.EXE";
    std::array<wchar_t, 1024> buffer{};
    bool failed_read = false;
    for (const DWORD view : {RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY}) {
        DWORD length = static_cast<DWORD>(buffer.size() * sizeof(wchar_t));
        const auto result = RegGetValueW(HKEY_LOCAL_MACHINE, key, nullptr,
            RRF_RT_REG_SZ | RRF_ZEROONFAILURE | view, nullptr, buffer.data(), &length);
        if (result == ERROR_SUCCESS) {
            if (length < 2 * sizeof(wchar_t) || length > buffer.size() * sizeof(wchar_t) ||
                length % sizeof(wchar_t) || buffer[length / sizeof(wchar_t) - 1] != L'\0') {
                return E_ACCESSDENIED;
            }
            path.assign(buffer.data(), length / sizeof(wchar_t) - 1);
            break;
        }
        if (result != ERROR_FILE_NOT_FOUND && result != ERROR_PATH_NOT_FOUND) failed_read = true;
    }
    if (path.empty()) return failed_read ? E_ACCESSDENIED : REGDB_E_CLASSNOTREG;
    const auto slash = path.find_last_of(L'\\');
    if (path.size() < 4 || path[1] != L':' || path[2] != L'\\' ||
        path.find_first_of(L"\"\r\n") != std::wstring::npos ||
        path.find(L'\0') != std::wstring::npos || slash == std::wstring::npos ||
        !equals(path.c_str() + slash + 1, L"WINWORD.EXE") ||
        GetDriveTypeW(path.substr(0, 3).c_str()) != DRIVE_FIXED) return E_ACCESSDENIED;
    return S_OK;
}

bool microsoft_image(const std::wstring& path, HANDLE file) {
    WINTRUST_FILE_INFO subject{};
    subject.cbStruct = sizeof(subject);
    subject.pcwszFilePath = path.c_str();
    subject.hFile = file;
    WINTRUST_DATA policy{};
    policy.cbStruct = sizeof(policy);
    policy.dwUIChoice = WTD_UI_NONE;
    policy.fdwRevocationChecks = WTD_REVOKE_NONE;
    policy.dwUnionChoice = WTD_CHOICE_FILE;
    policy.pFile = &subject;
    policy.dwStateAction = WTD_STATEACTION_VERIFY;
    policy.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
    GUID action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    const LONG result = WinVerifyTrust(nullptr, &action, &policy);
    bool microsoft = false;
    if (result == ERROR_SUCCESS) {
        auto* provider = WTHelperProvDataFromStateData(policy.hWVTStateData);
        auto* signer = provider ? WTHelperGetProvSignerFromChain(provider, 0, FALSE, 0) : nullptr;
        std::array<wchar_t, 128> organization{};
        if (signer && signer->csCertChain && signer->pasCertChain[0].pCert) {
            const DWORD length = CertGetNameStringW(
                signer->pasCertChain[0].pCert, CERT_NAME_ATTR_TYPE, 0,
                const_cast<char*>(szOID_ORGANIZATION_NAME), organization.data(),
                static_cast<DWORD>(organization.size()));
            microsoft = length > 1 && equals(organization.data(), L"Microsoft Corporation");
        }
    }
    policy.dwStateAction = WTD_STATEACTION_CLOSE;
    WinVerifyTrust(nullptr, &action, &policy);
    return microsoft;
}

bool same_path(const std::wstring& expected, HANDLE file) {
    std::array<wchar_t, 2048> name{};
    const DWORD result = GetFinalPathNameByHandleW(file, name.data(),
        static_cast<DWORD>(name.size()), FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    return result > 4 && result < name.size() &&
        std::wstring(name.data(), 4) == L"\\\\?\\" && equals(expected.c_str(), name.data() + 4);
}

bool exact_job(HANDLE process, const wchar_t* expected) {
    const Handle job(OpenJobObjectW(JOB_OBJECT_QUERY, FALSE, expected));
    if (!job) return false;
    BOOL member = FALSE;
    return IsProcessInJob(process, job.get(), &member) && member;
}

struct Windows {
    const WordChild& word;
    HWND result{};
    bool ambiguous{};
};

BOOL CALLBACK inspect_child(HWND window, LPARAM parameter) {
    auto& state = *reinterpret_cast<Windows*>(parameter);
    if (!state.word.owns(window)) return TRUE;
    std::array<wchar_t, 32> name{};
    if (!GetClassNameW(window, name.data(), static_cast<int>(name.size())) ||
        !equals(name.data(), L"_WwG")) return TRUE;
    if (state.result && state.result != window) {
        state.ambiguous = true;
        return FALSE;
    }
    state.result = window;
    return TRUE;
}

BOOL CALLBACK inspect_frame(HWND frame, LPARAM parameter) {
    auto& state = *reinterpret_cast<Windows*>(parameter);
    if (state.word.owns(frame)) EnumChildWindows(frame, inspect_child, parameter);
    return !state.ambiguous;
}
}

HRESULT SessionGate::acquire() {
    mutex_ = CreateMutexW(nullptr, FALSE, L"Local\\AITSnap.Word.Report.STA");
    if (!mutex_) return from_last_error();
    const DWORD result = WaitForSingleObject(mutex_, 0);
    if (result == WAIT_TIMEOUT) return RPC_E_CALL_REJECTED;
    if (result != WAIT_OBJECT_0 && result != WAIT_ABANDONED) return from_last_error();
    acquired_ = true;
    bool busy = false;
    const HRESULT scan = word_running(busy);
    return FAILED(scan) ? scan : (busy ? RPC_E_CALL_REJECTED : S_OK);
}

SessionGate::~SessionGate() {
    if (acquired_) ReleaseMutex(mutex_);
    if (mutex_) CloseHandle(mutex_);
}

HRESULT PrivateDesktop::create(const wchar_t* nonce) {
    original_ = GetThreadDesktop(GetCurrentThreadId());
    if (!original_) return from_last_error();
    name_ = std::wstring(L"AITSnap-Word-") + nonce;
    desktop_ = CreateDesktopW(name_.c_str(), nullptr, nullptr, 0,
        DESKTOP_CREATEWINDOW | DESKTOP_CREATEMENU | DESKTOP_ENUMERATE |
        DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS, nullptr);
    if (!desktop_) return from_last_error();
    return SetThreadDesktop(desktop_) ? S_OK : from_last_error();
}

PrivateDesktop::~PrivateDesktop() {
    if (!desktop_) return;
    if (original_) SetThreadDesktop(original_);
    CloseDesktop(desktop_);
}

HRESULT WordChild::start(const PrivateDesktop& desktop, const wchar_t* job_name, const wchar_t* seed) {
    if (!exact_job(GetCurrentProcess(), job_name)) return E_ACCESSDENIED;
    std::wstring path;
    const HRESULT installation = registered_image(path);
    if (FAILED(installation)) return installation;
    const Handle image(CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, nullptr));
    BY_HANDLE_FILE_INFORMATION info{};
    if (!image || !GetFileInformationByHandle(image.get(), &info) ||
        (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) ||
        !same_path(path, image.get()) || !microsoft_image(path, image.get())) return E_ACCESSDENIED;

    const std::wstring seed_path(seed);
    if (seed_path.find_first_of(L"\"\r\n") != std::wstring::npos) return E_INVALIDARG;
    std::wstring command = L"\"" + path + L"\" /a \"" + seed_path + L"\"";
    std::wstring desktop_arg = desktop.name();
    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    startup.lpDesktop = desktop_arg.data();
    PROCESS_INFORMATION started{};
    const auto install_directory = path.substr(0, path.find_last_of(L'\\'));
    if (!CreateProcessW(path.c_str(), command.data(), nullptr, nullptr, FALSE,
                        CREATE_SUSPENDED | CREATE_DEFAULT_ERROR_MODE, nullptr,
                        install_directory.c_str(), &startup, &started)) return from_last_error();
    process_ = started.hProcess;
    pid_ = started.dwProcessId;
    const Handle thread(started.hThread);
    std::array<wchar_t, 2048> actual{};
    DWORD length = static_cast<DWORD>(actual.size());
    if (!exact_job(process_, job_name) || GetProcessId(process_) != pid_ ||
        !QueryFullProcessImageNameW(process_, 0, actual.data(), &length) ||
        !equals(path.c_str(), actual.data())) return E_ACCESSDENIED;
    return ResumeThread(thread.get()) == 1 ? S_OK : from_last_error();
}

bool WordChild::owns(HWND window) const {
    DWORD actual{};
    return window && process_ && WaitForSingleObject(process_, 0) == WAIT_TIMEOUT &&
        GetWindowThreadProcessId(window, &actual) && actual == pid_;
}

HRESULT WordChild::model_window(const PrivateDesktop& desktop, HWND& window) const {
    const ULONGLONG deadline = GetTickCount64() + 12000;
    do {
        if (WaitForSingleObject(process_, 0) != WAIT_TIMEOUT) return E_ACCESSDENIED;
        Windows probe{*this};
        EnumDesktopWindows(desktop.get(), inspect_frame, reinterpret_cast<LPARAM>(&probe));
        if (probe.ambiguous) return E_ACCESSDENIED;
        if (probe.result && owns(probe.result)) {
            window = probe.result;
            return S_OK;
        }
        Sleep(100);
    } while (GetTickCount64() < deadline);
    return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
}

bool WordChild::wait_for_exit(DWORD milliseconds) const {
    return process_ && WaitForSingleObject(process_, milliseconds) == WAIT_OBJECT_0;
}

WordChild::~WordChild() {
    if (!process_) return;
    // This is the original CreateProcess handle, never an image-name or PID lookup.
    // On host loss/blocked COM the enclosing Job provides the same scoped cleanup.
    if (!wait_for_exit(0)) {
        TerminateProcess(process_, ERROR_TIMEOUT);
        wait_for_exit(1000);
    }
    CloseHandle(process_);
}
}
