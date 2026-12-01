// SPDX-License-Identifier: Apache-2.0
// The late-bound COM pattern and inline/table placement follow the public Qt Word bridge.

#include "word_process.h"
#include <oleacc.h>
#include <oleauto.h>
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

struct Session {
    Object app;
    Object doc;
    bool owned{};
    int security{};
    int alerts{};
    bool preferences_read{};
    void initialize(const word_process::WordChild& child, HWND document_window,
                    const wchar_t* bootstrap) {
        if (!child.owns(document_window)) throw ComFailure{E_ACCESSDENIED};
        IDispatch* dispatch{};
        require(AccessibleObjectFromWindow(document_window,OBJID_NATIVEOM,IID_IDispatch,
                                           reinterpret_cast<void**>(&dispatch)));
        auto window=Object(dispatch);
        if (!child.owns(document_window)) throw ComFailure{E_ACCESSDENIED};
        app=window.get(L"Application").object();
        if (app.get(L"Documents").object().get(L"Count").integer()!=1)
            throw ComFailure{E_ACCESSDENIED};
        doc=app.get(L"ActiveDocument").object();
        if (!equals_path(doc.get(L"FullName").text(),bootstrap))
            throw ComFailure{E_ACCESSDENIED};
        owned=true;
        security=app.get(L"AutomationSecurity").integer();
        alerts=app.get(L"DisplayAlerts").integer();
        preferences_read=true;
        app.put(L"AutomationSecurity",Value(3)); // msoAutomationSecurityForceDisable
        if (app.get(L"AutomationSecurity").integer()!=3) throw ComFailure{E_ACCESSDENIED};
        app.put(L"DisplayAlerts",Value(0));
        close();
    }
    void open_read_only(const wchar_t* path) {
        auto missing=Value::missing();
        // OpenNoRepairDialog has the same positional arguments in the VBA and
        // PIA contracts. Keep repair, visibility and MRU updates disabled.
        doc=app.get(L"Documents").object().call(L"OpenNoRepairDialog",{
            Value(path),Value(false),Value(true),Value(false),
            missing,missing,Value(false),missing,missing,missing,missing,
            Value(false),Value(false),missing,Value(true)
        }).object();
        if (!equals_path(doc.get(L"FullName").text(),path))
            throw ComFailure{E_ACCESSDENIED};
        if (doc.get(L"ReadOnly").integer()==0 || doc.get(L"ProtectionType").integer()!=-1 ||
            doc.get(L"Saved").integer()==0)
            throw ComFailure{E_ACCESSDENIED};
    }
    void close() {
        if (doc) {
            doc.call(L"Close",{Value(0)}); // discard any unverified changes
            doc=Object();
        }
    }
    void finish() {
        if (!owned) return;
        // Quit targets a verified private process even if close or restore
        // failed. The caller also checks the exact process actually exited.
        HRESULT failure=S_OK;
        const auto complete=[&failure](auto&& step) {
            try { step(); }
            catch (const ComFailure& error) { failure=error.code; }
            catch (...) { failure=E_FAIL; }
        };
        complete([this] { close(); });
        doc=Object();
        if (preferences_read) {
            complete([this] { app.put(L"AutomationSecurity",Value(security)); });
            complete([this] { app.put(L"DisplayAlerts",Value(alerts)); });
            preferences_read=false;
        }
        complete([this] { app.call(L"Quit",{Value(0)}); });
        app=Object();
        owned=false;
        require(failure);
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

using VerifyOutput = int (*)(void*);

// All document paths are in a private stage. The Rust worker holds both the
// immutable input and the file confirmed by read-only reopening.
int report_document(Session& session, int operation, const wchar_t* input, const wchar_t* output,
                    const wchar_t* marker,const wchar_t* fingerprint,const wchar_t* heading,
                    const wchar_t* const* images,const wchar_t* const* captions,int count,int table,
                    VerifyOutput verify_output,void* verify_context) {
        const auto committed=std::wstring(L"COMMITTED:")+fingerprint;
        session.open_read_only(input);
        auto& doc=session.doc;
        if (operation==2) { // inspect only, including crash recovery
            const auto found=find_marker(doc,marker);
            return found && found.get(L"Value").text()==committed ? 0 : 5;
        }
        if (find_marker(doc,marker)) return 5; // fail closed on either marker state
        if (operation==0) {
            return doc.get(L"ReadOnlyRecommended").integer()==0 ? 0 : 4;
        } // no document was opened for writing
        const auto before=image_count(doc);
        const auto prepared=std::wstring(L"PREPARED:")+fingerprint;
        doc.get(L"Variables").object().call(L"Add",{Value(marker),Value(prepared.c_str())});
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
        if (GetFileAttributesW(output)!=INVALID_FILE_ATTRIBUTES || GetLastError()!=ERROR_FILE_NOT_FOUND)
            throw ComFailure{E_ACCESSDENIED};
        doc.call(L"SaveAs2",{Value(output),Value(12),Value(false),Value::missing(),Value(false)});
        if (doc.get(L"Saved").integer()==0 || !equals_path(doc.get(L"FullName").text(),output))
            throw ComFailure{E_FAIL};
        // Bind the exact saved file while this Word document is still open.
        // A sharing conflict is a failed operation, with no post-close retry.
        if (!verify_output(verify_context)) return 5;
        session.close();
        session.open_read_only(output);
        const auto result=find_marker(session.doc,marker);
        return result && result.get(L"Value").text()==committed &&
            image_count(session.doc)==before+count ? 0 : 5;
}
}

extern "C" int aitsnap_word_document(int operation,const wchar_t* input,const wchar_t* output,
                                    const wchar_t* bootstrap,const wchar_t* owner_job,const wchar_t* nonce,
                                    const wchar_t* marker,const wchar_t* fingerprint,const wchar_t* heading,
                                    const wchar_t* const* images,const wchar_t* const* captions,
                                    int count,int table,VerifyOutput verify_output,void* verify_context) noexcept {
    try {
        word_process::SessionGate gate;
        require(gate.acquire());
        word_process::PrivateDesktop desktop;
        require(desktop.create(nonce));
        Apartment apartment;
        word_process::WordChild child;
        require(child.start(desktop,owner_job,bootstrap));
        HWND document_window{};
        require(child.model_window(desktop,document_window));
        Session session;
        session.initialize(child,document_window,bootstrap);
        const int result=report_document(session,operation,input,output,marker,
            fingerprint,heading,images,captions,count,table,verify_output,verify_context);
        session.finish();
        return child.wait_for_exit(4000) ? result : 5;
    } catch (const ComFailure& failure) {
        return outcome(failure.code);
    } catch (...) {
        return 4;
    }
}
