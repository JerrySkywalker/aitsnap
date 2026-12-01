// SPDX-License-Identifier: Apache-2.0
// The late-bound COM pattern and inline/table placement follow the public Qt Word bridge.

#define NOMINMAX
#include <windows.h>
#include <oleauto.h>
#include <tlhelp32.h>
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace {
struct ComFailure { HRESULT code; };
void require(HRESULT result) {
    if (FAILED(result)) throw ComFailure{result};
}

class Object;
class Value {
public:
    VARIANT data{};
    Value() { VariantInit(&data); }
    explicit Value(int value) : Value() { data.vt=VT_I4; data.lVal=value; }
    explicit Value(double value) : Value() { data.vt=VT_R8; data.dblVal=value; }
    explicit Value(bool value) : Value() {
        data.vt=VT_BOOL; data.boolVal=value ? VARIANT_TRUE : VARIANT_FALSE;
    }
    explicit Value(const wchar_t* text) : Value() {
        data.bstrVal=SysAllocString(text);
        if (!data.bstrVal) throw ComFailure{E_OUTOFMEMORY};
        data.vt=VT_BSTR;
    }
    explicit Value(IDispatch* pointer) : Value() {
        data.vt=VT_DISPATCH; data.pdispVal=pointer; pointer->AddRef();
    }
    static Value missing() {
        Value value;
        value.data.vt=VT_ERROR;
        value.data.scode=DISP_E_PARAMNOTFOUND;
        return value;
    }
    Value(const Value& other) : Value() { require(VariantCopy(&data,&other.data)); }
    Value(Value&& other) noexcept : data(other.data) { VariantInit(&other.data); }
    ~Value() { VariantClear(&data); }
    int integer() const {
        Value result;
        require(VariantChangeType(&result.data,const_cast<VARIANT*>(&data),0,VT_I4));
        return result.data.lVal;
    }
    double number() const {
        Value result;
        require(VariantChangeType(&result.data,const_cast<VARIANT*>(&data),0,VT_R8));
        return result.data.dblVal;
    }
    std::wstring text() const {
        if (data.vt!=VT_BSTR || !data.bstrVal) throw ComFailure{DISP_E_TYPEMISMATCH};
        return std::wstring(data.bstrVal,SysStringLen(data.bstrVal));
    }
    Object object() const;
};

class Object {
public:
    Object() = default;
    explicit Object(IDispatch* value) : pointer(value,[](IDispatch* p){ if(p) p->Release(); }) {}
    explicit operator bool() const { return bool(pointer); }
    IDispatch* raw() const { return pointer.get(); }
    Value invoke(const wchar_t* name,WORD operation,const std::vector<Value>& arguments={}) const {
        if (!pointer) throw ComFailure{E_POINTER};
        auto member_name=const_cast<LPOLESTR>(name);
        DISPID member{};
        require(pointer->GetIDsOfNames(IID_NULL,&member_name,1,LOCALE_USER_DEFAULT,&member));
        struct Args {
            std::vector<VARIANTARG> storage;
            ~Args() { for (auto& item : storage) VariantClear(&item); }
        } args{std::vector<VARIANTARG>(arguments.size())};
        for (size_t i=0;i<arguments.size();++i)
            require(VariantCopy(&args.storage[i],&arguments[arguments.size()-1-i].data));
        DISPID put=DISPID_PROPERTYPUT;
        DISPPARAMS params{args.storage.data(), nullptr, static_cast<UINT>(args.storage.size()), 0};
        if (operation==DISPATCH_PROPERTYPUT) {
            params.rgdispidNamedArgs=&put;
            params.cNamedArgs=1;
        }
        EXCEPINFO detail{};
        Value result;
        const auto status=pointer->Invoke(member,IID_NULL,LOCALE_USER_DEFAULT,operation,
                                          &params,&result.data,&detail,nullptr);
        if (detail.pfnDeferredFillIn) detail.pfnDeferredFillIn(&detail);
        const auto reason=detail.scode;
        SysFreeString(detail.bstrSource);
        SysFreeString(detail.bstrDescription);
        SysFreeString(detail.bstrHelpFile);
        require(status==DISP_E_EXCEPTION && FAILED(reason) ? reason : status);
        return result;
    }
    Value get(const wchar_t* name) const { return invoke(name,DISPATCH_PROPERTYGET); }
    Value call(const wchar_t* name,const std::vector<Value>& values={}) const {
        return invoke(name,DISPATCH_METHOD,values);
    }
    Value item(int index) const {
        return invoke(L"Item",DISPATCH_METHOD|DISPATCH_PROPERTYGET,{Value(index)});
    }
    void put(const wchar_t* name,const Value& value) const {
        invoke(name,DISPATCH_PROPERTYPUT,{value});
    }
private:
    std::shared_ptr<IDispatch> pointer;
};

Object Value::object() const {
    if (data.vt!=VT_DISPATCH || !data.pdispVal) throw ComFailure{DISP_E_TYPEMISMATCH};
    data.pdispVal->AddRef();
    return Object(data.pdispVal);
}

struct Apartment {
    Apartment() { require(CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE)); }
    ~Apartment() { CoUninitialize(); }
};

bool equals_path(const std::wstring& actual,const wchar_t* path) {
    return CompareStringOrdinal(actual.c_str(),-1,path,-1,TRUE)==CSTR_EQUAL;
}

bool word_in_session() {
    DWORD current{};
    if (!ProcessIdToSessionId(GetCurrentProcessId(),&current))
        throw ComFailure{HRESULT_FROM_WIN32(GetLastError())};
    const auto snapshot=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0);
    if (snapshot==INVALID_HANDLE_VALUE) throw ComFailure{HRESULT_FROM_WIN32(GetLastError())};
    PROCESSENTRY32W info{};
    info.dwSize=sizeof(info);
    bool found=false;
    auto advanced=Process32FirstW(snapshot,&info);
    while (advanced) {
        if (CompareStringOrdinal(info.szExeFile,-1,L"WINWORD.EXE",-1,TRUE)==CSTR_EQUAL) {
            DWORD session{};
            if (!ProcessIdToSessionId(info.th32ProcessID,&session) || current==session) {
                found=true;
                break;
            }
        }
        advanced=Process32NextW(snapshot,&info);
    }
    const auto error=advanced ? ERROR_SUCCESS : GetLastError();
    CloseHandle(snapshot);
    if (!found && error!=ERROR_NO_MORE_FILES && error!=ERROR_SUCCESS)
        throw ComFailure{HRESULT_FROM_WIN32(error)};
    return found;
}

struct Session {
    Object app;
    Object doc;
    bool owned{};
    int security{};
    int alerts{};
    bool preferences_read{};
    void initialize() {
        // Let the prior, private preflight instance exit. An existing user
        // Word session remains untouched and yields a retryable busy result.
        for (int retry=0; word_in_session();++retry) {
            if (retry==20) throw ComFailure{RPC_E_CALL_REJECTED};
            Sleep(100);
        }
        // Word's published application CLSID. Skip ProgID routines that can
        // register an unrecognized class or trigger automatic installation.
        constexpr CLSID word_class{0x000209ff,0,0,{0xc0,0,0,0,0,0,0,0x46}};
        IDispatch* raw{};
        require(CoCreateInstance(word_class,nullptr,CLSCTX_LOCAL_SERVER|CLSCTX_NO_CODE_DOWNLOAD,
                                 IID_IDispatch,reinterpret_cast<void**>(&raw)));
        app=Object(raw);
        // Never change settings or quit an instance with any preexisting documents.
        if (app.get(L"Documents").object().get(L"Count").integer()!=0)
            throw ComFailure{RPC_E_CALL_REJECTED};
        owned=true;
        security=app.get(L"AutomationSecurity").integer();
        alerts=app.get(L"DisplayAlerts").integer();
        preferences_read=true;
        app.put(L"AutomationSecurity",Value(3)); // msoAutomationSecurityForceDisable
        if (app.get(L"AutomationSecurity").integer()!=3) throw ComFailure{E_ACCESSDENIED};
        app.put(L"DisplayAlerts",Value(0));
    }
    void open(const wchar_t* path,bool readonly) {
        auto missing=Value::missing();
        // OpenNoRepairDialog has the same positional arguments in the VBA and
        // PIA contracts. Keep repair, visibility and MRU updates disabled.
        doc=app.get(L"Documents").object().call(L"OpenNoRepairDialog",{
            Value(path),Value(false),Value(readonly),Value(false),
            missing,missing,Value(false),missing,missing,missing,missing,
            Value(false),Value(false),missing,Value(true)
        }).object();
        if (!equals_path(doc.get(L"FullName").text(),path))
            throw ComFailure{E_ACCESSDENIED};
        if (!readonly && (doc.get(L"ReadOnly").integer()!=0 ||
                         doc.get(L"ProtectionType").integer()!=-1 ||
                         doc.get(L"Saved").integer()==0))
            throw ComFailure{E_ACCESSDENIED};
    }
    void close() {
        if (doc) {
            doc.call(L"Close",{Value(0)}); // discard any unverified changes
            doc=Object();
        }
    }
    void finish() {
        close();
        if (!owned) return;
        if (preferences_read) {
            app.put(L"AutomationSecurity",Value(security));
            app.put(L"DisplayAlerts",Value(alerts));
            preferences_read=false;
        }
        if (app.get(L"Documents").object().get(L"Count").integer()!=0)
            throw ComFailure{RPC_E_CALL_REJECTED};
        app.call(L"Quit",{Value(0)});
        owned=false;
    }
    ~Session() {
        try { finish(); }
        catch (...) { /* Parent bounds the helper, and Word remains independently owned. */ }
    }
};

Object end_range(const Object& document) {
    const auto end=std::max(0,document.get(L"Content").object().get(L"End").integer()-1);
    return document.call(L"Range",{Value(end),Value(end)}).object();
}

Object find_marker(const Object& document,const wchar_t* name) {
    const auto variables=document.get(L"Variables").object();
    const auto n=variables.get(L"Count").integer();
    if (n<0 || n>4096) throw ComFailure{E_ACCESSDENIED};
    for (int i=1;i<=n;++i) {
        const auto item=variables.item(i).object();
        if (CompareStringOrdinal(item.get(L"Name").text().c_str(),-1,name,-1,TRUE)==CSTR_EQUAL)
            return item;
    }
    return {};
}

int image_count(const Object& doc) {
    return doc.get(L"InlineShapes").object().get(L"Count").integer();
}

void insert_picture(const Object& document,const Object& range,const wchar_t* path,
                    double width,double height) {
    const auto shape=document.get(L"InlineShapes").object().call(L"AddPicture",{
        Value(path),Value(false),Value(true),Value(range.raw())
    }).object();
    const auto w=shape.get(L"Width").number(), h=shape.get(L"Height").number();
    if (!std::isfinite(w)||!std::isfinite(h)||!(w>0)||!(h>0)) throw ComFailure{E_FAIL};
    const auto factor=std::min({1.0,width/w,height/h});
    if (factor<1) {
        shape.put(L"LockAspectRatio",Value(-1));
        shape.put(L"Width",Value(w*factor));
    }
}

void paragraph(const Object& where,const wchar_t* text) {
    if (!text || !*text) return;
    const auto value=std::wstring(L"\r")+text+L"\r";
    where.call(L"InsertAfter",{Value(value.c_str())});
}

int outcome(HRESULT code) {
    if (code==REGDB_E_CLASSNOTREG || code==CO_E_CLASSSTRING || code==CO_E_SERVER_EXEC_FAILURE)
        return 2;
    if (code==RPC_E_CALL_REJECTED || code==RPC_E_SERVERCALL_RETRYLATER ||
        code==HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION)) return 3;
    return 4;
}
}

// Both paths name ordinary private staging files. The caller holds the selected destination.
extern "C" int aitsnap_word_document(int operation,const wchar_t* path,const wchar_t* marker,
                                    const wchar_t* fingerprint,const wchar_t* heading,
                                    const wchar_t* const* images,const wchar_t* const* captions,
                                    int count,int table) noexcept {
    try {
        Apartment apartment;
        Session session;
        session.initialize();
        const auto committed=std::wstring(L"COMMITTED:")+fingerprint;
        session.open(path,operation!=1);
        auto& doc=session.doc;
        if (operation==2) { // inspect only, including crash recovery
            const auto found=find_marker(doc,marker);
            const bool verified=found && found.get(L"Value").text()==committed;
            session.finish();
            return verified ? 0 : 5;
        }
        if (find_marker(doc,marker)) return 5; // fail closed on either marker state
        if (operation==0) {
            const bool editable=doc.get(L"ProtectionType").integer()==-1 &&
                doc.get(L"ReadOnlyRecommended").integer()==0;
            session.finish();
            return editable ? 0 : 4;
        } // no document was opened for writing
        const auto before=image_count(doc);
        const auto prepared=std::wstring(L"PREPARED:")+fingerprint;
        doc.get(L"Variables").object().call(L"Add",{Value(marker),Value(prepared.c_str())});
        doc.call(L"Save");
        paragraph(end_range(doc),heading);

        const auto page=end_range(doc).get(L"Sections").object().item(1).object().get(L"PageSetup").object();
        const auto width=page.get(L"PageWidth").number()-page.get(L"LeftMargin").number()-page.get(L"RightMargin").number();
        const auto height=page.get(L"PageHeight").number()-page.get(L"TopMargin").number()-page.get(L"BottomMargin").number()-48;
        if (!std::isfinite(width)||!std::isfinite(height)||width<72||height<36) throw ComFailure{E_FAIL};

        Object grid;
        int offset=0;
        if (table) {
            const auto end=end_range(doc);
            const int rows=(count+1)/2;
            grid=doc.get(L"Tables").object().call(L"Add",{
                Value(end.raw()),Value(rows),Value(2)
            }).object();
            offset=std::max(0,grid.get(L"Rows").object().get(L"Count").integer()-rows);
        }
        for (int i=0;i<count;++i) {
            if (grid) {
                const auto cell=grid.call(L"Cell",{Value(offset+i/2+1),Value(i%2+1)}).object();
                const auto start=cell.get(L"Range").object().get(L"Start").integer();
                insert_picture(doc,doc.call(L"Range",{Value(start),Value(start)}).object(),
                               images[i],width/2-12,height);
                const auto end=cell.get(L"Range").object().get(L"End").integer()-2;
                paragraph(doc.call(L"Range",{Value(end),Value(end)}).object(),captions[i]);
            } else {
                insert_picture(doc,end_range(doc),images[i],width,height);
                paragraph(end_range(doc),captions[i]);
            }
        }
        const auto variable=find_marker(doc,marker);
        variable.put(L"Value",Value(committed.c_str()));
        if (image_count(doc)!=before+count) throw ComFailure{E_FAIL};
        doc.call(L"Save");
        if (doc.get(L"Saved").integer()==0) throw ComFailure{E_FAIL};
        session.close();
        session.open(path,true);
        const auto result=find_marker(session.doc,marker);
        const bool verified=result && result.get(L"Value").text()==committed &&
            image_count(session.doc)==before+count;
        session.finish();
        return verified ? 0 : 5;
    } catch (const ComFailure& failure) {
        return outcome(failure.code);
    } catch (...) {
        return 4;
    }
}
