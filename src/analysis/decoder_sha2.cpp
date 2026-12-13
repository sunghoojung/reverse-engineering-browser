#include "decoder_internal.hpp"

#include <algorithm>
#include <array>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

#include "reb/decoder.hpp"

namespace reb {
namespace decoder_detail {
namespace {

constexpr std::array<std::uint32_t, 64> kSha256RoundConstants = {
    0x428a2f98U, 0x71374491U, 0xb5c0fbcfU, 0xe9b5dba5U, 0x3956c25bU, 0x59f111f1U, 0x923f82a4U,
    0xab1c5ed5U, 0xd807aa98U, 0x12835b01U, 0x243185beU, 0x550c7dc3U, 0x72be5d74U, 0x80deb1feU,
    0x9bdc06a7U, 0xc19bf174U, 0xe49b69c1U, 0xefbe4786U, 0x0fc19dc6U, 0x240ca1ccU, 0x2de92c6fU,
    0x4a7484aaU, 0x5cb0a9dcU, 0x76f988daU, 0x983e5152U, 0xa831c66dU, 0xb00327c8U, 0xbf597fc7U,
    0xc6e00bf3U, 0xd5a79147U, 0x06ca6351U, 0x14292967U, 0x27b70a85U, 0x2e1b2138U, 0x4d2c6dfcU,
    0x53380d13U, 0x650a7354U, 0x766a0abbU, 0x81c2c92eU, 0x92722c85U, 0xa2bfe8a1U, 0xa81a664bU,
    0xc24b8b70U, 0xc76c51a3U, 0xd192e819U, 0xd6990624U, 0xf40e3585U, 0x106aa070U, 0x19a4c116U,
    0x1e376c08U, 0x2748774cU, 0x34b0bcb5U, 0x391c0cb3U, 0x4ed8aa4aU, 0x5b9cca4fU, 0x682e6ff3U,
    0x748f82eeU, 0x78a5636fU, 0x84c87814U, 0x8cc70208U, 0x90befffaU, 0xa4506cebU, 0xbef9a3f7U,
    0xc67178f2U,
};

class Sha256 final {
 public:
  void Update(std::span<const std::uint8_t> input) noexcept {
    total_size_ += input.size();
    std::size_t position = 0;
    while (position < input.size()) {
      const std::size_t copied = std::min(input.size() - position, block_.size() - block_size_);
      std::copy_n(input.begin() + static_cast<std::ptrdiff_t>(position), copied,
                  block_.begin() + static_cast<std::ptrdiff_t>(block_size_));
      block_size_ += copied;
      position += copied;
      if (block_size_ == block_.size()) {
        Transform();
        block_size_ = 0;
      }
    }
  }

  std::vector<std::uint8_t> Final() noexcept {
    const std::uint64_t bit_size = static_cast<std::uint64_t>(total_size_) * 8U;
    block_[block_size_++] = 0x80U;
    if (block_size_ > 56) {
      std::fill(block_.begin() + static_cast<std::ptrdiff_t>(block_size_), block_.end(), 0U);
      Transform();
      block_size_ = 0;
    }
    std::fill(block_.begin() + static_cast<std::ptrdiff_t>(block_size_), block_.begin() + 56, 0U);
    for (std::size_t index = 0; index < 8; ++index) {
      block_[63 - index] = static_cast<std::uint8_t>(bit_size >> (index * 8U));
    }
    Transform();
    std::vector<std::uint8_t> digest(32);
    for (std::size_t index = 0; index < state_.size(); ++index) {
      digest[index * 4] = static_cast<std::uint8_t>(state_[index] >> 24U);
      digest[index * 4 + 1] = static_cast<std::uint8_t>(state_[index] >> 16U);
      digest[index * 4 + 2] = static_cast<std::uint8_t>(state_[index] >> 8U);
      digest[index * 4 + 3] = static_cast<std::uint8_t>(state_[index]);
    }
    return digest;
  }

 private:
  void Transform() noexcept {
    std::array<std::uint32_t, 64> schedule{};
    for (std::size_t index = 0; index < 16; ++index) {
      const std::size_t offset = index * 4;
      schedule[index] = (static_cast<std::uint32_t>(block_[offset]) << 24U) |
                        (static_cast<std::uint32_t>(block_[offset + 1]) << 16U) |
                        (static_cast<std::uint32_t>(block_[offset + 2]) << 8U) |
                        static_cast<std::uint32_t>(block_[offset + 3]);
    }
    for (std::size_t index = 16; index < schedule.size(); ++index) {
      const std::uint32_t s0 = std::rotr(schedule[index - 15], 7) ^
                               std::rotr(schedule[index - 15], 18) ^ (schedule[index - 15] >> 3U);
      const std::uint32_t s1 = std::rotr(schedule[index - 2], 17) ^
                               std::rotr(schedule[index - 2], 19) ^ (schedule[index - 2] >> 10U);
      schedule[index] = schedule[index - 16] + s0 + schedule[index - 7] + s1;
    }
    std::uint32_t a = state_[0];
    std::uint32_t b = state_[1];
    std::uint32_t c = state_[2];
    std::uint32_t d = state_[3];
    std::uint32_t e = state_[4];
    std::uint32_t f = state_[5];
    std::uint32_t g = state_[6];
    std::uint32_t h = state_[7];
    for (std::size_t index = 0; index < schedule.size(); ++index) {
      const std::uint32_t sum1 = std::rotr(e, 6) ^ std::rotr(e, 11) ^ std::rotr(e, 25);
      const std::uint32_t choice = (e & f) ^ (~e & g);
      const std::uint32_t first =
          h + sum1 + choice + kSha256RoundConstants[index] + schedule[index];
      const std::uint32_t sum0 = std::rotr(a, 2) ^ std::rotr(a, 13) ^ std::rotr(a, 22);
      const std::uint32_t majority = (a & b) ^ (a & c) ^ (b & c);
      const std::uint32_t second = sum0 + majority;
      h = g;
      g = f;
      f = e;
      e = d + first;
      d = c;
      c = b;
      b = a;
      a = first + second;
    }
    state_[0] += a;
    state_[1] += b;
    state_[2] += c;
    state_[3] += d;
    state_[4] += e;
    state_[5] += f;
    state_[6] += g;
    state_[7] += h;
  }

  std::array<std::uint32_t, 8> state_ = {
      0x6a09e667U, 0xbb67ae85U, 0x3c6ef372U, 0xa54ff53aU,
      0x510e527fU, 0x9b05688cU, 0x1f83d9abU, 0x5be0cd19U,
  };
  std::array<std::uint8_t, 64> block_{};
  std::size_t block_size_ = 0;
  std::size_t total_size_ = 0;
};

constexpr std::array<std::uint64_t, 80> kSha512RoundConstants = {
    0x428a2f98d728ae22ULL, 0x7137449123ef65cdULL, 0xb5c0fbcfec4d3b2fULL, 0xe9b5dba58189dbbcULL,
    0x3956c25bf348b538ULL, 0x59f111f1b605d019ULL, 0x923f82a4af194f9bULL, 0xab1c5ed5da6d8118ULL,
    0xd807aa98a3030242ULL, 0x12835b0145706fbeULL, 0x243185be4ee4b28cULL, 0x550c7dc3d5ffb4e2ULL,
    0x72be5d74f27b896fULL, 0x80deb1fe3b1696b1ULL, 0x9bdc06a725c71235ULL, 0xc19bf174cf692694ULL,
    0xe49b69c19ef14ad2ULL, 0xefbe4786384f25e3ULL, 0x0fc19dc68b8cd5b5ULL, 0x240ca1cc77ac9c65ULL,
    0x2de92c6f592b0275ULL, 0x4a7484aa6ea6e483ULL, 0x5cb0a9dcbd41fbd4ULL, 0x76f988da831153b5ULL,
    0x983e5152ee66dfabULL, 0xa831c66d2db43210ULL, 0xb00327c898fb213fULL, 0xbf597fc7beef0ee4ULL,
    0xc6e00bf33da88fc2ULL, 0xd5a79147930aa725ULL, 0x06ca6351e003826fULL, 0x142929670a0e6e70ULL,
    0x27b70a8546d22ffcULL, 0x2e1b21385c26c926ULL, 0x4d2c6dfc5ac42aedULL, 0x53380d139d95b3dfULL,
    0x650a73548baf63deULL, 0x766a0abb3c77b2a8ULL, 0x81c2c92e47edaee6ULL, 0x92722c851482353bULL,
    0xa2bfe8a14cf10364ULL, 0xa81a664bbc423001ULL, 0xc24b8b70d0f89791ULL, 0xc76c51a30654be30ULL,
    0xd192e819d6ef5218ULL, 0xd69906245565a910ULL, 0xf40e35855771202aULL, 0x106aa07032bbd1b8ULL,
    0x19a4c116b8d2d0c8ULL, 0x1e376c085141ab53ULL, 0x2748774cdf8eeb99ULL, 0x34b0bcb5e19b48a8ULL,
    0x391c0cb3c5c95a63ULL, 0x4ed8aa4ae3418acbULL, 0x5b9cca4f7763e373ULL, 0x682e6ff3d6b2b8a3ULL,
    0x748f82ee5defb2fcULL, 0x78a5636f43172f60ULL, 0x84c87814a1f0ab72ULL, 0x8cc702081a6439ecULL,
    0x90befffa23631e28ULL, 0xa4506cebde82bde9ULL, 0xbef9a3f7b2c67915ULL, 0xc67178f2e372532bULL,
    0xca273eceea26619cULL, 0xd186b8c721c0c207ULL, 0xeada7dd6cde0eb1eULL, 0xf57d4f7fee6ed178ULL,
    0x06f067aa72176fbaULL, 0x0a637dc5a2c898a6ULL, 0x113f9804bef90daeULL, 0x1b710b35131c471bULL,
    0x28db77f523047d84ULL, 0x32caab7b40c72493ULL, 0x3c9ebe0a15c9bebcULL, 0x431d67c49c100d4cULL,
    0x4cc5d4becb3e42b6ULL, 0x597f299cfc657e2aULL, 0x5fcb6fab3ad6faecULL, 0x6c44198c4a475817ULL,
};

class Sha512 final {
 public:
  explicit Sha512(const bool sha384) : sha384_(sha384) {
    if (sha384_) {
      state_ = {0xcbbb9d5dc1059ed8ULL, 0x629a292a367cd507ULL, 0x9159015a3070dd17ULL,
                0x152fecd8f70e5939ULL, 0x67332667ffc00b31ULL, 0x8eb44a8768581511ULL,
                0xdb0c2e0d64f98fa7ULL, 0x47b5481dbefa4fa4ULL};
    }
  }

  void Update(std::span<const std::uint8_t> input) noexcept {
    total_size_ += input.size();
    std::size_t position = 0;
    while (position < input.size()) {
      const std::size_t copied = std::min(input.size() - position, block_.size() - block_size_);
      std::copy_n(input.begin() + static_cast<std::ptrdiff_t>(position), copied,
                  block_.begin() + static_cast<std::ptrdiff_t>(block_size_));
      block_size_ += copied;
      position += copied;
      if (block_size_ == block_.size()) {
        Transform();
        block_size_ = 0;
      }
    }
  }

  std::vector<std::uint8_t> Final() noexcept {
    const std::uint64_t low_bits = static_cast<std::uint64_t>(total_size_) << 3U;
    const std::uint64_t high_bits = static_cast<std::uint64_t>(total_size_) >> 61U;
    block_[block_size_++] = 0x80U;
    if (block_size_ > 112) {
      std::fill(block_.begin() + static_cast<std::ptrdiff_t>(block_size_), block_.end(), 0U);
      Transform();
      block_size_ = 0;
    }
    std::fill(block_.begin() + static_cast<std::ptrdiff_t>(block_size_), block_.begin() + 112, 0U);
    for (std::size_t index = 0; index < 8; ++index) {
      block_[119 - index] = static_cast<std::uint8_t>(high_bits >> (index * 8U));
      block_[127 - index] = static_cast<std::uint8_t>(low_bits >> (index * 8U));
    }
    Transform();
    const std::size_t digest_size = sha384_ ? 48 : 64;
    std::vector<std::uint8_t> digest(digest_size);
    for (std::size_t index = 0; index < digest_size / 8; ++index) {
      for (std::size_t byte = 0; byte < 8; ++byte) {
        digest[index * 8 + byte] = static_cast<std::uint8_t>(state_[index] >> ((7U - byte) * 8U));
      }
    }
    return digest;
  }

 private:
  void Transform() noexcept {
    std::array<std::uint64_t, 80> schedule{};
    for (std::size_t index = 0; index < 16; ++index) {
      const std::size_t offset = index * 8;
      for (std::size_t byte = 0; byte < 8; ++byte) {
        schedule[index] = (schedule[index] << 8U) | block_[offset + byte];
      }
    }
    for (std::size_t index = 16; index < schedule.size(); ++index) {
      const std::uint64_t s0 = std::rotr(schedule[index - 15], 1) ^
                               std::rotr(schedule[index - 15], 8) ^ (schedule[index - 15] >> 7U);
      const std::uint64_t s1 = std::rotr(schedule[index - 2], 19) ^
                               std::rotr(schedule[index - 2], 61) ^ (schedule[index - 2] >> 6U);
      schedule[index] = schedule[index - 16] + s0 + schedule[index - 7] + s1;
    }
    std::uint64_t a = state_[0];
    std::uint64_t b = state_[1];
    std::uint64_t c = state_[2];
    std::uint64_t d = state_[3];
    std::uint64_t e = state_[4];
    std::uint64_t f = state_[5];
    std::uint64_t g = state_[6];
    std::uint64_t h = state_[7];
    for (std::size_t index = 0; index < schedule.size(); ++index) {
      const std::uint64_t sum1 = std::rotr(e, 14) ^ std::rotr(e, 18) ^ std::rotr(e, 41);
      const std::uint64_t choice = (e & f) ^ (~e & g);
      const std::uint64_t first =
          h + sum1 + choice + kSha512RoundConstants[index] + schedule[index];
      const std::uint64_t sum0 = std::rotr(a, 28) ^ std::rotr(a, 34) ^ std::rotr(a, 39);
      const std::uint64_t majority = (a & b) ^ (a & c) ^ (b & c);
      const std::uint64_t second = sum0 + majority;
      h = g;
      g = f;
      f = e;
      e = d + first;
      d = c;
      c = b;
      b = a;
      a = first + second;
    }
    state_[0] += a;
    state_[1] += b;
    state_[2] += c;
    state_[3] += d;
    state_[4] += e;
    state_[5] += f;
    state_[6] += g;
    state_[7] += h;
  }

  bool sha384_ = false;
  std::array<std::uint64_t, 8> state_ = {
      0x6a09e667f3bcc908ULL, 0xbb67ae8584caa73bULL, 0x3c6ef372fe94f82bULL, 0xa54ff53a5f1d36f1ULL,
      0x510e527fade682d1ULL, 0x9b05688c2b3e6c1fULL, 0x1f83d9abfb41bd6bULL, 0x5be0cd19137e2179ULL,
  };
  std::array<std::uint8_t, 128> block_{};
  std::size_t block_size_ = 0;
  std::size_t total_size_ = 0;
};

}  // namespace

std::vector<std::uint8_t> Sha2Digest(const JwtAlgorithm algorithm,
                                     std::span<const std::uint8_t> input) {
  if (algorithm == JwtAlgorithm::kHs256) {
    Sha256 hash;
    hash.Update(input);
    return hash.Final();
  }
  Sha512 hash(algorithm == JwtAlgorithm::kHs384);
  hash.Update(input);
  return hash.Final();
}

std::vector<std::uint8_t> HmacSha2(const JwtAlgorithm algorithm,
                                   std::span<const std::uint8_t> key,
                                   std::span<const std::uint8_t> input) {
  const std::size_t block_size = algorithm == JwtAlgorithm::kHs256 ? 64 : 128;
  std::vector<std::uint8_t> normalized_key;
  if (key.size() > block_size) {
    normalized_key = Sha2Digest(algorithm, key);
  } else {
    normalized_key.assign(key.begin(), key.end());
  }
  normalized_key.resize(block_size, 0);
  std::vector<std::uint8_t> inner(block_size + input.size());
  std::vector<std::uint8_t> outer(block_size);
  for (std::size_t index = 0; index < block_size; ++index) {
    inner[index] = normalized_key[index] ^ 0x36U;
    outer[index] = normalized_key[index] ^ 0x5cU;
  }
  std::copy(input.begin(), input.end(), inner.begin() + static_cast<std::ptrdiff_t>(block_size));
  const std::vector<std::uint8_t> inner_digest = Sha2Digest(algorithm, inner);
  outer.insert(outer.end(), inner_digest.begin(), inner_digest.end());
  return Sha2Digest(algorithm, outer);
}

}  // namespace decoder_detail
}  // namespace reb
