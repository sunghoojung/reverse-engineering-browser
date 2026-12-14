import Foundation
import WebKit

// WebKit raises an exception when a request it already stopped is answered.
// It stops requests when the page navigates, reloads or loses its content
// process, which can happen while native work for a request still runs. Each
// request is started when WebKit hands it over and leaves exactly once:
// finished by its single reply, or stopped by WebKit. Only started requests
// are kept, because a released request's address can be reused by a later
// one. Main thread only, like WebKit's start and stop calls.
struct SchemeTaskRegistry {
  private var started = Set<ObjectIdentifier>()

  mutating func start(_ task: WKURLSchemeTask) {
    dispatchPrecondition(condition: .onQueue(.main))
    started.insert(ObjectIdentifier(task))
  }

  mutating func stop(_ task: WKURLSchemeTask) {
    dispatchPrecondition(condition: .onQueue(.main))
    started.remove(ObjectIdentifier(task))
  }

  // True once, for the reply that may still reach WebKit.
  mutating func finish(_ task: WKURLSchemeTask) -> Bool {
    dispatchPrecondition(condition: .onQueue(.main))
    return started.remove(ObjectIdentifier(task)) != nil
  }
}
