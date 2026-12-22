#ifndef REB_RECORDING_IPC_HPP_
#define REB_RECORDING_IPC_HPP_

// Messages of the recorder's control connection that carry file descriptors,
// and a client for it. The browser process and the tests speak this; the
// wire is components/reverse_engineering_browser/common/native_recording_protocol.h.

#include <cstdint>
#include <string>
#include <vector>

#include "components/reverse_engineering_browser/common/native_recording_protocol.h"

namespace reb::recording {

// Sends a reply with `descriptors` as SCM_RIGHTS in the same message.
[[nodiscard]] bool SendReply(int socket,
                             const RecorderReply& reply,
                             const std::vector<int>& descriptors,
                             std::string& error);
// Receives one reply and the descriptors that came with it. The caller owns
// and closes them.
[[nodiscard]] bool ReceiveReply(int socket,
                                RecorderReply& reply,
                                std::vector<int>& descriptors,
                                std::string& error);
[[nodiscard]] bool SendRequest(int socket, const RecorderRequest& request, std::string& error);
// Reads one request. `closed` is true when the peer closed the connection
// before the first byte, which is the normal end of a connection.
[[nodiscard]] bool ReceiveRequest(int socket,
                                  RecorderRequest& request,
                                  bool& closed,
                                  std::string& error);

struct ReceivedRing final {
  RecorderGrantedRing ring;
  int descriptor = -1;
};

// A connection to a running recorder.
class RecorderClient final {
 public:
  RecorderClient() = default;
  RecorderClient(const RecorderClient&) = delete;
  RecorderClient& operator=(const RecorderClient&) = delete;
  ~RecorderClient();

  [[nodiscard]] bool Connect(const std::string& socket_path,
                             const std::string& token_path,
                             std::uint64_t session_id,
                             std::string& error);
  // The status the recorder answered; rings and their descriptors in `rings`.
  [[nodiscard]] bool Grant(std::uint64_t owner,
                           std::uint32_t main_rings,
                           std::uint32_t worker_rings,
                           RecorderStatus& status,
                           std::vector<ReceivedRing>& rings,
                           std::string& error);
  // Sends the request and waits for no reply: the recorder gives none. `unused`:
  // the process never got a page.
  [[nodiscard]] bool Release(std::uint64_t owner, std::string& error, bool unused = false);
  // Tells the recorder that the process `process_id` (0 if unknown) is being
  // configured as `owner`, before it can run a script.
  [[nodiscard]] bool Announce(std::uint64_t owner,
                              std::uint32_t process_id,
                              RecorderStatus& status,
                              std::string& error);
  [[nodiscard]] bool Status(RecorderReply& reply, std::string& error);

 private:
  int socket_ = -1;
};

}  // namespace reb::recording

#endif  // REB_RECORDING_IPC_HPP_
