// The one function of include/v8-callbacks.h that the transport calls, for the
// tests outside V8. What V8 does then is proved by its own tests
// (RebJsDispatchWorkersReportWhenTheConfigurationArrives); the tests here say
// when the renderer asks for it, and what the isolates find when they look.
#ifndef REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_CALLBACKS_STUB_H_
#define REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_CALLBACKS_STUB_H_

namespace v8 {
inline void (*on_js_sites_changed)() = nullptr;
inline void JsSitesChanged() {
  if (on_js_sites_changed)
    on_js_sites_changed();
}
}  // namespace v8

#endif  // REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_CALLBACKS_STUB_H_
