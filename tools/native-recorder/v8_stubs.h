// The few V8 macros the recording stream writer uses.
#ifndef REB_TOOLS_NATIVE_RECORDER_V8_STUBS_H_
#define REB_TOOLS_NATIVE_RECORDER_V8_STUBS_H_

#include <cstdio>
#include <cstdlib>

#define V8_EXPORT
#define V8_EXPORT_PRIVATE
#define CHECK(condition)                                                   \
  do {                                                                     \
    if (!(condition)) {                                                    \
      std::fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #condition); \
      std::abort();                                                        \
    }                                                                      \
  } while (false)
#define CHECK_EQ(a, b) CHECK((a) == (b))
#define CHECK_LE(a, b) CHECK((a) <= (b))
#define DCHECK(condition) CHECK(condition)
#define DCHECK_LT(a, b) CHECK((a) < (b))
#define UNREACHABLE() std::abort()

#endif  // REB_TOOLS_NATIVE_RECORDER_V8_STUBS_H_
