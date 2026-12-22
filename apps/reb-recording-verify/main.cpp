// reb-recording-verify: checks a recording's files against conditions 1 to 4 of
// "Complete" in protocol/native-recording-stream-v1.md and says which one fails.
#include <fcntl.h>
#include <unistd.h>

#include <cerrno>
#include <cstring>
#include <iostream>
#include <string>
#include <string_view>

#include "reb/recording_verify.hpp"

namespace {

constexpr int kExitComplete = 0;
constexpr int kExitNotComplete = 1;
constexpr int kExitUsage = 2;
// A light recording with nothing missing: not a complete one, and no failure.
constexpr int kExitInputsOnly = 3;

void PrintUsage(const char* program) {
  std::cerr << "Usage: " << program
            << " [--json] [--json-out PATH] [--browser-status PATH] RECORDING_DIRECTORY\n"
            << "--json prints the report as JSON instead of text; --json-out also writes the\n"
               "JSON to PATH, readable by the user only, and prints the text report.\n"
               "--browser-status names the file the browser writes about its dealings with the\n"
               "recorder; one that says something went wrong makes the recording not complete.\n"
            << "Exit status: 0 every stream is whole and nothing is missing, 1 something\n"
               "is not, 2 for a usage error, 3 nothing is missing from a light recording,\n"
               "which holds the outside inputs and no step. Condition 5 is not checked.\n";
}

// The report's data for a program that reads it, written readable by the user
// only like the recording it describes.
bool WriteJsonFile(const std::string& path, const std::string& json) {
  const int descriptor = open(path.c_str(), O_CREAT | O_TRUNC | O_WRONLY | O_CLOEXEC, 0600);
  if (descriptor < 0) {
    std::cerr << "Cannot write " << path << ": " << std::strerror(errno) << '\n';
    return false;
  }
  std::size_t done = 0;
  while (done < json.size()) {
    const ssize_t written = write(descriptor, json.data() + done, json.size() - done);
    if (written < 0 && errno == EINTR) {
      continue;
    }
    if (written < 0) {
      std::cerr << "Cannot write " << path << ": " << std::strerror(errno) << '\n';
      close(descriptor);
      return false;
    }
    done += static_cast<std::size_t>(written);
  }
  close(descriptor);
  return true;
}

}  // namespace

int main(const int argc, char* argv[]) {
  bool json = false;
  std::string json_out;
  std::string browser_status;
  std::string directory;
  for (int index = 1; index < argc; ++index) {
    const std::string_view argument(argv[index]);
    if (argument == "--json") {
      json = true;
    } else if (argument == "--json-out" && index + 1 < argc) {
      json_out = argv[++index];
    } else if (argument == "--browser-status" && index + 1 < argc) {
      browser_status = argv[++index];
    } else if (!argument.empty() && argument.front() == '-') {
      PrintUsage(argv[0]);
      return kExitUsage;
    } else if (directory.empty()) {
      directory = argument;
    } else {
      PrintUsage(argv[0]);
      return kExitUsage;
    }
  }
  if (directory.empty()) {
    PrintUsage(argv[0]);
    return kExitUsage;
  }
  const reb::recording::VerifyReport report =
      reb::recording::VerifyRecording(directory, browser_status);
  std::cout << (json ? reb::recording::ReportToJson(report) : reb::recording::FormatReport(report));
  if (!json_out.empty() && !WriteJsonFile(json_out, reb::recording::ReportToJson(report))) {
    return kExitUsage;
  }
  return report.complete()      ? kExitComplete
         : report.inputs_only() ? kExitInputsOnly
                                : kExitNotComplete;
}
