#include "reb/recording_inputs.hpp"

namespace reb::recording {
namespace {

constexpr std::uint8_t kEntity = 0x30;
constexpr std::uint8_t kSlots = 0x31;
constexpr std::uint8_t kCall = 0x32;
constexpr std::uint8_t kEnter = 0x34;
constexpr std::uint8_t kExit = 0x35;
constexpr std::uint8_t kBuffer = 0x36;
constexpr std::uint8_t kCallback = 0x38;
constexpr std::uint8_t kRead = 0x39;
constexpr std::uint8_t kWrite = 0x3b;
constexpr std::uint8_t kGet = 0x3c;
constexpr std::uint8_t kMore = 0x3d;
constexpr std::uint8_t kPlace = 0x3e;

constexpr std::uint64_t kTagInt = 0x04;
constexpr std::uint64_t kTagDouble = 0x05;
constexpr std::uint64_t kTagNotKept = 0x0d;
constexpr std::uint64_t kEntityFunction = 2;
// A host_write of another V8 function: its name, the target, then its cells.
constexpr std::uint64_t kOtherWrite = 14;
// Descriptor flag bits 6 and 5.
constexpr std::uint64_t kNotDescribed = std::uint64_t{0x40} << 48;
constexpr std::uint64_t kUnreadOwnProperties = std::uint64_t{0x20} << 48;

// The records that decide control, by the kinds of the contract, and the two
// that no record goes on past. Every other record (a blob's words, a realm, an
// instance, a grown memory) can stand between a record and its host_more.
bool EndsAnOpenRecord(const std::uint8_t kind) noexcept {
  return kind == 0x08 || (kind >= 0x11 && kind <= 0x14) || (kind >= 0x22 && kind <= 0x28) ||
         kind == 0x2a || kind == 0x2b || kind == kPlace;
}

}  // namespace

const char* NotHeldName(const NotHeld what) noexcept {
  switch (what) {
    case NotHeld::kTooLarge:
      return "too_large";
    case NotHeld::kTooDeep:
      return "too_deep";
    case NotHeld::kTooMany:
      return "too_many";
    case NotHeld::kAccessor:
      return "accessor";
    case NotHeld::kProxy:
      return "proxy";
    case NotHeld::kUnsupported:
      return "unsupported";
    case NotHeld::kInternal:
      return "internal";
    case NotHeld::kBudget:
      return "budget";
    case NotHeld::kUnreadable:
      return "unreadable";
    case NotHeld::kNotWatched:
      return "not_watched";
    case NotHeld::kContentNotDescribed:
      return "content_not_described";
    case NotHeld::kSharedMemory:
      return "shared_memory";
    case NotHeld::kCrossingsDropped:
      return "crossings_dropped";
    case NotHeld::kOwnPropertiesNotKept:
      return "own_properties_not_kept";
  }
  return "unknown";
}

const char* InputRecordName(const std::uint8_t kind) noexcept {
  static constexpr const char* kNames[] = {
      "host_entity", "host_slots",  "host_call",   "host_return",   "host_enter",
      "host_exit",   "host_buffer", "host_settle", "host_callback", "host_read",
      "host_label",  "host_write",  "host_get"};
  return kind >= kEntity && kind <= kGet ? kNames[kind - kEntity] : "unknown";
}

void InputScan::Note(const NotHeld what, const std::uint64_t index, const std::uint64_t count) {
  NotHeldCount& mark = marks_[{what, kind_}];
  if (mark.count == 0) {
    mark.first_word = index;
  }
  mark.count += count;
}

const char* InputScan::Header(const std::uint8_t kind,
                              const std::uint8_t count,
                              const std::uint64_t payload,
                              const std::uint64_t index) {
  reading_ = false;
  if (kind == kMore) {
    if (!open_ || kind_ != (payload & 0xff) || !full_) {
      return "a host_more follows no record of its kind with 255 words";
    }
    // The raw words of every record stand in its first piece: what follows is
    // cells, but for the bytes of a kind that is not read.
    full_ = count == 255;
    plan_ = "";
    reading_ = true;
    return nullptr;
  }
  if (kind < kEntity || kind > kGet) {
    if (EndsAnOpenRecord(kind)) {
      open_ = false;
    }
    return nullptr;
  }
  kind_ = kind;
  open_ = true;
  full_ = count == 255;
  reading_ = true;
  bits_next_ = false;
  embedders_task_ = kind == kWrite && payload == kOtherWrite;
  payload_ = payload;
  position_ = 0;
  plan_ = "";
  rest_ = 'C';
  if (kind == kEnter) {
    ++entries_open_;
  } else if (kind == kExit && entries_open_ > 0) {
    --entries_open_;
  }
  switch (kind) {
    case kEntity:
      plan_ = "RC";
      break;
    case kSlots:
      plan_ = "R";
      break;
    case kCall:
    case kEnter:
      plan_ = "CCR";
      break;
    case kBuffer:
      rest_ = 'R';
      break;
    case kCallback: {
      const std::uint64_t which = payload;
      // The two with a counted list, whose count is a raw word.
      plan_ = which == 3 ? "CCCR" : which == 14 ? "CCCCR" : "";
      rest_ = which >= 1 && which <= 17 ? 'C' : 'R';
      break;
    }
    case kRead: {
      const std::uint64_t which = payload & 0xff;
      if (which == 10) {
        // The time, then the answer: a string cell for the zone's name.
        plan_ = ((payload >> 8) & 3) == 2 ? "RC" : "";
        rest_ = 'R';
      } else if (which != 6 && which != 7 && which != 9) {
        rest_ = 'R';
      }
      if (which == 7) {
        Note(NotHeld::kSharedMemory, index);
      }
      break;
    }
    case kWrite:
      rest_ = payload >= 1 && payload <= 18 ? 'C' : 'R';
      break;
    case kGet:
      rest_ = payload >= 1 && payload <= 5 ? 'C' : 'R';
      break;
    default:
      break;
  }
  return nullptr;
}

const char* InputScan::Word(const std::uint64_t word, const std::uint64_t index) {
  if (!reading_) {
    return nullptr;
  }
  const std::uint64_t position = position_++;
  if (bits_next_) {
    bits_next_ = false;
    return nullptr;
  }
  const char step = *plan_ != '\0' ? *plan_++ : rest_;
  if (step == 'R') {
    if (kind_ == kEntity && position == 0) {
      if ((word & kNotDescribed) != 0) {
        Note(NotHeld::kContentNotDescribed, index);
      }
      if ((word & kUnreadOwnProperties) != 0) {
        Note(NotHeld::kOwnPropertiesNotKept, index);
      }
      // A function's word after its name is raw: its script and position.
      if ((word >> 56) == kEntityFunction) {
        plan_ = "CR";
      } else {
        plan_ = "C";
      }
    } else if (kind_ == kBuffer && position == 2 && (payload_ >> 42) == 2) {
      if (word < 1 || word > 10) {
        return "a host_buffer names an unknown reason";
      }
      Note(static_cast<NotHeld>(word), index);
    } else if (kind_ == kRead && position == 0 && (payload_ & 0xff) == 11) {
      Note(NotHeld::kCrossingsDropped, index, word);
    }
    return nullptr;
  }
  const std::uint64_t tag = word >> 56;
  // No target, then the number of a callback: what follows is the data the
  // embedder gets back in its microtask. The page can never see that object, so
  // one V8 cannot describe is nothing the page was given and the stream lost.
  if ((position == 1 && word != 0) || (position == 2 && tag != kTagInt)) {
    embedders_task_ = false;
  }
  if (embedders_task_ && position == 3 && tag == kTagNotKept &&
      static_cast<NotHeld>((word >> 48) & 0xff) == NotHeld::kUnsupported) {
    return nullptr;
  }
  if (tag == kTagDouble) {
    bits_next_ = true;
  } else if (tag == kTagNotKept) {
    const std::uint64_t reason = (word >> 48) & 0xff;
    if (reason < 1 || reason > 9) {
      return "a not kept cell names an unknown reason";
    }
    Note(static_cast<NotHeld>(reason), index);
  }
  return nullptr;
}

}  // namespace reb::recording
