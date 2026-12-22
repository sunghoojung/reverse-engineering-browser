#include "reb/recording_ipc.hpp"

#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

#include <cerrno>
#include <cstring>
#include <span>

#include "reb/local_ipc.hpp"

namespace reb::recording {
namespace {

constexpr std::size_t kControlBytes = 256;

}  // namespace

bool SendReply(const int socket,
               const RecorderReply& reply,
               const std::vector<int>& descriptors,
               std::string& error) {
  if (descriptors.size() > kMaxRingsPerGrant) {
    error = "too many descriptors for one reply";
    return false;
  }
  iovec chunk{const_cast<RecorderReply*>(&reply), sizeof(reply)};
  alignas(cmsghdr) char control[kControlBytes] = {};
  msghdr message{};
  message.msg_iov = &chunk;
  message.msg_iovlen = 1;
  if (!descriptors.empty()) {
    const std::size_t payload = descriptors.size() * sizeof(int);
    message.msg_control = control;
    message.msg_controllen = static_cast<socklen_t>(CMSG_SPACE(payload));
    cmsghdr* header = CMSG_FIRSTHDR(&message);
    header->cmsg_level = SOL_SOCKET;
    header->cmsg_type = SCM_RIGHTS;
    header->cmsg_len = static_cast<socklen_t>(CMSG_LEN(payload));
    std::memcpy(CMSG_DATA(header), descriptors.data(), payload);
  }
  for (;;) {
    const ssize_t sent = sendmsg(socket, &message, 0);
    if (sent == static_cast<ssize_t>(sizeof(reply))) {
      return true;
    }
    if (sent < 0 && errno == EINTR) {
      continue;
    }
    error =
        sent < 0 ? std::string("send failed: ") + std::strerror(errno) : "a reply was sent in part";
    return false;
  }
}

bool ReceiveReply(const int socket,
                  RecorderReply& reply,
                  std::vector<int>& descriptors,
                  std::string& error) {
  iovec chunk{&reply, sizeof(reply)};
  alignas(cmsghdr) char control[kControlBytes] = {};
  msghdr message{};
  message.msg_iov = &chunk;
  message.msg_iovlen = 1;
  message.msg_control = control;
  message.msg_controllen = sizeof(control);
  ssize_t received = 0;
  for (;;) {
    received = recvmsg(socket, &message, 0);
    if (received < 0 && errno == EINTR) {
      continue;
    }
    break;
  }
  // Take whatever descriptors arrived first, so none is left open on a refusal.
  descriptors.clear();
  for (cmsghdr* header = CMSG_FIRSTHDR(&message); header != nullptr;
       header = CMSG_NXTHDR(&message, header)) {
    if (header->cmsg_level == SOL_SOCKET && header->cmsg_type == SCM_RIGHTS) {
      const std::size_t count = (header->cmsg_len - CMSG_LEN(0)) / sizeof(int);
      for (std::size_t index = 0; index < count; ++index) {
        int descriptor = -1;
        std::memcpy(&descriptor, CMSG_DATA(header) + index * sizeof(int), sizeof(int));
        descriptors.push_back(descriptor);
      }
    }
  }
  if (received != static_cast<ssize_t>(sizeof(reply))) {
    error = received < 0 ? std::string("receive failed: ") + std::strerror(errno)
                         : "the recorder closed the connection or sent a short reply";
    for (const int descriptor : descriptors) {
      close(descriptor);
    }
    descriptors.clear();
    return false;
  }
  if (reply.magic != kRecorderMagic || reply.version != kRecorderProtocolVersion ||
      reply.ring_count > kMaxRingsPerGrant || descriptors.size() != reply.ring_count) {
    error = "the reply is not one this client understands";
    for (const int descriptor : descriptors) {
      close(descriptor);
    }
    descriptors.clear();
    return false;
  }
  return true;
}

bool SendRequest(const int socket, const RecorderRequest& request, std::string& error) {
  return WriteExact(socket, std::as_bytes(std::span(&request, 1)), error);
}

bool ReceiveRequest(const int socket, RecorderRequest& request, bool& closed, std::string& error) {
  closed = false;
  auto* bytes = reinterpret_cast<std::byte*>(&request);
  std::size_t have = 0;
  while (have < sizeof(request)) {
    const ssize_t count = read(socket, bytes + have, sizeof(request) - have);
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count == 0 && have == 0) {
      closed = true;
      return false;
    }
    if (count <= 0) {
      error = count < 0 ? std::string("read failed: ") + std::strerror(errno)
                        : "a request was cut short";
      return false;
    }
    have += static_cast<std::size_t>(count);
  }
  if (request.magic != kRecorderMagic || request.version != kRecorderProtocolVersion) {
    error = "a request with a wrong magic or version";
    return false;
  }
  return true;
}

RecorderClient::~RecorderClient() {
  if (socket_ >= 0) {
    close(socket_);
  }
}

bool RecorderClient::Connect(const std::string& socket_path,
                             const std::string& token_path,
                             const std::uint64_t session_id,
                             std::string& error) {
  socket_ = ConnectAuthenticatedLocalIpc(socket_path, token_path, session_id, error);
  return socket_ >= 0;
}

bool RecorderClient::Grant(const std::uint64_t owner,
                           const std::uint32_t main_rings,
                           const std::uint32_t worker_rings,
                           RecorderStatus& status,
                           std::vector<ReceivedRing>& rings,
                           std::string& error) {
  rings.clear();
  RecorderRequest request;
  request.kind = RecorderRequestKind::kGrant;
  request.owner = owner;
  request.main_rings = main_rings;
  request.worker_rings = worker_rings;
  RecorderReply reply;
  std::vector<int> descriptors;
  if (!SendRequest(socket_, request, error) || !ReceiveReply(socket_, reply, descriptors, error)) {
    return false;
  }
  status = reply.status;
  for (std::uint32_t index = 0; index < reply.ring_count; ++index) {
    rings.push_back({reply.rings[index], descriptors[index]});
  }
  return true;
}

bool RecorderClient::Release(const std::uint64_t owner, std::string& error, const bool unused) {
  RecorderRequest request;
  request.kind = RecorderRequestKind::kRelease;
  request.owner = owner;
  request.unused = unused ? 1 : 0;
  return SendRequest(socket_, request, error);
}

bool RecorderClient::Announce(const std::uint64_t owner,
                              const std::uint32_t process_id,
                              RecorderStatus& status,
                              std::string& error) {
  RecorderRequest request;
  request.kind = RecorderRequestKind::kAnnounce;
  request.owner = owner;
  request.process_id = process_id;
  RecorderReply reply;
  std::vector<int> descriptors;
  if (!SendRequest(socket_, request, error) || !ReceiveReply(socket_, reply, descriptors, error)) {
    return false;
  }
  status = reply.status;
  return true;
}

bool RecorderClient::Status(RecorderReply& reply, std::string& error) {
  RecorderRequest request;
  request.kind = RecorderRequestKind::kStatus;
  std::vector<int> descriptors;
  return SendRequest(socket_, request, error) && ReceiveReply(socket_, reply, descriptors, error);
}

}  // namespace reb::recording
