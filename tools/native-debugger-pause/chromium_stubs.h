// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Working stand-ins of the pinned Blink and content types the pausing debugger
// overlay uses, on top of the base and Mojo ones. Each signature here is copied
// from the header at the revisions in `browser/config/*.rev`, so a host
// compiler checks the overlay's names, overloads and conversions, and the
// behaviour is the part of the real one these files depend on: what a frame
// still has at each step of going away, and who is told in which order.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CHROMIUM_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CHROMIUM_STUBS_H_

#include <algorithm>
#include <cstring>
#include <map>
#include <memory>
#include <string>
#include <vector>

#include "mojo_stubs.h"
#include "value_stubs.h"

namespace stand_in {
class Page;
}

namespace blink {

class WebLocalFrameObserver;

class DocumentToken {
 public:
  explicit DocumentToken(base::UnguessableToken token) : token_(token) {}
  const base::UnguessableToken& value() const { return token_; }

 private:
  base::UnguessableToken token_;
};
using LocalFrameToken = DocumentToken;

class WebDocument {
 public:
  explicit WebDocument(const DocumentToken& token) : token_(token) {}
  const DocumentToken& Token() const { return token_; }

 private:
  const DocumentToken token_;
};

class WebFrame {
 public:
  WebFrame* Parent() const { return parent; }
  WebFrame* parent = nullptr;
};

class WebLocalFrame : public WebFrame {
 public:
  static WebLocalFrame* FrameForCurrentContext() { return current_context; }
  LocalFrameToken GetLocalFrameToken() const { return token; }
  WebDocument GetDocument() const { return WebDocument(document); }

  static inline WebLocalFrame* current_context = nullptr;
  LocalFrameToken token{base::UnguessableToken::Create()};
  DocumentToken document{base::UnguessableToken::Create()};
  stand_in::Page* page = nullptr;
  // Ending a pause sets every frame of the page going again through this. A
  // frame that is being detached loses it before its observers are told.
  bool has_scheduler = true;
  std::vector<WebLocalFrameObserver*> observers;
};

// third_party/blink/public/web/web_local_frame_observer.h
class WebLocalFrameObserver {
 public:
  virtual void OnFrameDetached() = 0;

 protected:
  explicit WebLocalFrameObserver(WebLocalFrame* frame) : frame_(frame) {
    frame_->observers.push_back(this);
  }
  virtual ~WebLocalFrameObserver() {
    if (frame_) {
      std::erase(frame_->observers, this);
    }
  }

 private:
  WebLocalFrame* frame_;
};

enum class BFCacheStateChange { kStoredToBFCache, kRestoredFromBFCache, kNoChange };

class AssociatedInterfaceRegistry {
 public:
  template <typename Interface>
  using ReceiverBinder = base::RepeatingCallback<void(mojo::PendingAssociatedReceiver<Interface>)>;
  template <typename Interface>
  void AddInterface(const std::common_type_t<ReceiverBinder<Interface>&> binder) {
    binders_[Interface::Name_] = std::make_shared<ReceiverBinder<Interface>>(binder);
  }
  template <typename Interface>
  void Bind(mojo::PendingAssociatedReceiver<Interface> receiver) {
    const auto found = binders_.find(Interface::Name_);
    if (found != binders_.end()) {
      std::static_pointer_cast<ReceiverBinder<Interface>>(found->second)->Run(std::move(receiver));
    }
  }

 private:
  std::map<std::string, std::shared_ptr<void>> binders_;
};

class Platform {
 public:
  static Platform* Current() {
    static Platform platform;
    return &platform;
  }
  scoped_refptr<base::SingleThreadTaskRunner> GetIOTaskRunner() const {
    return base::RunnerOf(stand_in::Queue::kRendererIo);
  }
};

}  // namespace blink

namespace content {

class BrowserThread {
 public:
  enum ID { UI, IO };
};
inline scoped_refptr<base::SingleThreadTaskRunner> GetUIThreadTaskRunner(int = 0) {
  return base::RunnerOf(stand_in::Queue::kUi);
}

class RenderFrameObserver;
class RenderFrame {
 public:
  explicit RenderFrame(blink::WebLocalFrame* frame) : frame_(frame) {}
  blink::WebLocalFrame* GetWebFrame() { return frame_; }
  blink::AssociatedInterfaceRegistry* GetAssociatedInterfaceRegistry() { return &registry_; }

  std::vector<RenderFrameObserver*> observers;

 private:
  blink::WebLocalFrame* frame_;
  blink::AssociatedInterfaceRegistry registry_;
};

class RenderFrameObserver {
 public:
  explicit RenderFrameObserver(RenderFrame* frame) : frame_(frame) {
    frame_->observers.push_back(this);
  }
  virtual ~RenderFrameObserver() { std::erase(frame_->observers, this); }
  virtual void OnDestruct() = 0;
  virtual void DidCommitProvisionalLoad(ui::PageTransition) {}
  virtual void DidSetPageLifecycleState(blink::BFCacheStateChange) {}
  RenderFrame* render_frame() const { return frame_; }

 private:
  RenderFrame* frame_;
};

class WebContents;
class RenderFrameHost;
struct GlobalRequestID {};
}  // namespace content

// url/gurl.h, url/origin.h: enough of an address to tell pages apart.
class GURL {
 public:
  GURL() = default;
  explicit GURL(std::string_view spec) : spec_(spec) {}
  const std::string& spec() const { return spec_; }

 private:
  std::string spec_;
};
namespace url {
class Origin {
 public:
  static Origin Create(const GURL& url) {
    Origin origin;
    const std::string& spec = url.spec();
    const std::size_t host = spec.find("://");
    origin.scheme_ = spec.substr(0, std::min(host, spec.find(':')));
    origin.text_ = host == std::string::npos ? "null" : spec.substr(0, spec.find('/', host + 3));
    return origin;
  }
  std::string Serialize() const { return text_; }
  const std::string& scheme() const { return scheme_; }

 private:
  std::string scheme_;
  std::string text_;
};
}  // namespace url

namespace blink {
// third_party/blink/public/mojom/loader/resource_load_info.mojom
namespace mojom {
struct ResourceLoadInfo {
  std::int64_t request_id = 0;
  GURL final_url;
  std::string method;
  int http_status_code = 0;
  int net_error = 0;
  bool was_cached = false;
};
}  // namespace mojom

class AssociatedInterfaceProvider {
 public:
  explicit AssociatedInterfaceProvider(std::weak_ptr<content::RenderFrame> renderer)
      : renderer_(std::move(renderer)) {}
  template <typename Interface>
  void GetInterface(mojo::AssociatedRemote<Interface>* remote) {
    // The binding waits on the page's own queue, as a frame-associated
    // interface does.
    base::RunnerOf(stand_in::Queue::kPage)
        ->PostTask(FROM_HERE,
                   base::BindOnce(
                       [](std::weak_ptr<content::RenderFrame> renderer,
                          mojo::PendingAssociatedReceiver<Interface> receiver) {
                         if (const auto alive = renderer.lock()) {
                           alive->GetAssociatedInterfaceRegistry()->Bind(std::move(receiver));
                         } else {
                           // Chromium drops a message for a frame the renderer
                           // does not have any more with the pipe ends in it
                           // still unread, so nobody hears of it.
                           static auto* const unread =
                               new std::vector<mojo::PendingAssociatedReceiver<Interface>>();
                           unread->push_back(std::move(receiver));
                         }
                       },
                       renderer_, remote->BindNewEndpointAndPassReceiver()));
  }

 private:
  std::weak_ptr<content::RenderFrame> renderer_;
};
}  // namespace blink

namespace content {

class BrowserContext {
 public:
  const base::FilePath& GetPath() const { return path; }
  base::FilePath path;
};

struct GlobalRenderFrameHostId {
  int frame_routing_id = 0;
  bool operator==(const GlobalRenderFrameHostId&) const = default;
};

// content/public/browser/frame_tree_node_id.h: one frame of a tab, whichever
// document it shows.
class FrameTreeNodeId {
 public:
  FrameTreeNodeId() = default;
  explicit FrameTreeNodeId(std::int32_t id) : id_(id) {}
  std::int32_t value() const { return id_; }
  bool operator==(const FrameTreeNodeId&) const = default;

 private:
  std::int32_t id_ = -1;
};

// Names one document of a frame, and nothing once that document has gone.
class WeakDocumentPtr {
 public:
  WeakDocumentPtr() = default;
  explicit WeakDocumentPtr(std::weak_ptr<RenderFrameHost*> document)
      : document_(std::move(document)) {}
  RenderFrameHost* AsRenderFrameHostIfValid() const {
    const auto document = document_.lock();
    return document ? *document : nullptr;
  }

 private:
  std::weak_ptr<RenderFrameHost*> document_;
};

class RenderProcessHost;
class RenderFrameHost {
 public:
  enum class LifecycleState {
    kPendingCommit,
    kActive,
    kPrerendering,
    kInBackForwardCache,
    kPendingDeletion,
  };
  const blink::DocumentToken& GetDocumentToken() const { return document; }
  static inline RenderFrameHost* FromID(const GlobalRenderFrameHostId& id);
  GlobalRenderFrameHostId GetGlobalId() const { return id; }
  FrameTreeNodeId GetFrameTreeNodeId() const { return tree_node; }
  inline RenderProcessHost* GetProcess() const;
  blink::AssociatedInterfaceProvider* GetRemoteAssociatedInterfaces() { return &interfaces; }
  LifecycleState GetLifecycleState() const { return lifecycle; }
  bool IsActive() const { return lifecycle == LifecycleState::kActive; }
  bool IsRenderFrameLive() const { return live; }
  BrowserContext* GetBrowserContext() const { return context; }
  GURL GetLastCommittedURL() const { return url; }
  url::Origin GetLastCommittedOrigin() const { return url::Origin::Create(url); }
  const std::string& GetFrameName() const { return name; }
  RenderFrameHost* GetParentOrOuterDocument() const { return parent; }
  WeakDocumentPtr GetWeakDocumentPtr() const { return WeakDocumentPtr(document_data); }

  GlobalRenderFrameHostId id;
  FrameTreeNodeId tree_node;
  bool live = true;
  GURL url;
  std::string name;
  RenderFrameHost* parent = nullptr;
  BrowserContext* context = nullptr;
  // Made anew for each document the frame commits.
  std::shared_ptr<RenderFrameHost*> document_data = std::make_shared<RenderFrameHost*>(this);
  blink::DocumentToken document{base::UnguessableToken::Null()};
  LifecycleState lifecycle = LifecycleState::kActive;
  std::uint64_t console_id = 0;
  WebContents* contents = nullptr;
  blink::AssociatedInterfaceProvider interfaces{std::weak_ptr<RenderFrame>()};
};

class WebContentsObserver;
class WebContents {
 public:
  WebContents() = default;
  WebContents(const WebContents&) = delete;
  WebContents& operator=(const WebContents&) = delete;
  // Lets every observer go, as ~WebContentsImpl does.
  inline ~WebContents();
  static WebContents* FromRenderFrameHost(RenderFrameHost* frame) { return frame->contents; }
  const std::u16string& GetTitle() const { return title; }
  std::u16string title;
  std::vector<WebContentsObserver*> observers;
};

class WebContentsObserver {
 public:
  WebContentsObserver() = default;
  explicit WebContentsObserver(WebContents* contents) { Observe(contents); }
  virtual ~WebContentsObserver() { Observe(nullptr); }
  WebContents* web_contents() const { return contents_; }
  virtual void ResourceLoadComplete(RenderFrameHost*,
                                    const GlobalRequestID&,
                                    const GURL&,
                                    const blink::mojom::ResourceLoadInfo&) {}
  virtual void RenderFrameHostStateChanged(RenderFrameHost*,
                                           RenderFrameHost::LifecycleState,
                                           RenderFrameHost::LifecycleState) {}
  virtual void RenderFrameDeleted(RenderFrameHost*) {}

 protected:
  void Observe(WebContents* contents) {
    if (contents_) {
      std::erase(contents_->observers, this);
    }
    contents_ = contents;
    if (contents_) {
      contents_->observers.push_back(this);
    }
  }

 private:
  friend class WebContents;
  WebContents* contents_ = nullptr;
};

WebContents::~WebContents() {
  for (WebContentsObserver* const observer : observers) {
    observer->contents_ = nullptr;
  }
}

class RenderProcessHost {
 public:
  class iterator {
   public:
    bool IsAtEnd() const { return at_end_; }
    void Advance() { at_end_ = true; }
    RenderProcessHost* GetCurrentValue() const {
      static RenderProcessHost host;
      return &host;
    }

   private:
    bool at_end_ = false;
  };
  static iterator AllHostsIterator() { return iterator(); }
  bool IsInitializedAndNotDead() const { return alive; }
  bool FastShutdownStarted() { return ended_by_browser; }
  template <typename Callback>
  void ForEachRenderFrameHost(Callback callback) {
    for (RenderFrameHost* const frame : frames) {
      callback(frame);
    }
  }
  static inline std::vector<RenderFrameHost*> frames;
  static inline bool alive = true;
  static inline bool ended_by_browser = false;
};

RenderFrameHost* RenderFrameHost::FromID(const GlobalRenderFrameHostId& id) {
  const auto found =
      std::ranges::find(RenderProcessHost::frames, id,
                        [](const RenderFrameHost* frame) { return frame->GetGlobalId(); });
  return found == RenderProcessHost::frames.end() ? nullptr : *found;
}

RenderProcessHost* RenderFrameHost::GetProcess() const {
  return RenderProcessHost::AllHostsIterator().GetCurrentValue();
}

}  // namespace content

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CHROMIUM_STUBS_H_
