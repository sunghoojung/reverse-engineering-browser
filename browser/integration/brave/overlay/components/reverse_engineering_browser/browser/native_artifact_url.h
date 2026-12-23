// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_ARTIFACT_URL_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_ARTIFACT_URL_H_

#include <algorithm>
#include <cstddef>
#include <string>
#include <string_view>

#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "url/gurl.h"

namespace reb {

// The URL that names a request's body, header blocks and cookie lists in the
// artifact store: scheme, host, explicit port, path and query, never
// credentials or a fragment, and the origin alone past the artifact URL bound.
// A data: URL gives its media type, because the rest of it is the body. Empty
// only for a URL that is not valid.
inline std::string NativeArtifactUrl(const GURL& url) {
  if (!url.is_valid()) {
    return {};
  }
  std::string spec(url.scheme());
  spec.append(":");
  const std::string_view path = url.path();
  if (url.SchemeIs("data")) {
    constexpr std::size_t kMediaTypeBytes = 256;
    spec.append(path.substr(0, std::min(path.find(','), kMediaTypeBytes)));
    return spec;
  }
  if (!url.host().empty() || url.SchemeIs("file")) {
    spec.append("//").append(url.host());
    if (const int port = url.IntPort(); port > 0) {
      spec.append(":").append(std::to_string(port));
    }
  }
  const std::size_t origin = spec.size();
  spec.append(path);
  if (url.has_query()) {
    spec.append("?").append(url.query());
  }
  if (spec.size() > kNativeArtifactMaxUrlBytes) {
    spec.resize(origin);
  }
  return spec;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_ARTIFACT_URL_H_
