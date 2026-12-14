import Darwin
import Foundation

// A child in its own process group: each subscription CLI (AgentCLI.swift)
// and its one-shot status commands run here, with stdout read in whole lines
// and a kill that takes the whole group. Foundation only, so it compiles into
// tools/check-agent-core.swift.

final class AgentChildProcess: @unchecked Sendable {
  // A stream-json or ACP line carries one message, which can echo back a turn
  // of any size, so lines are read whole whatever their length.
  let pid: pid_t
  private let inputFD: Int32
  private let lock = NSLock()
  private let writes = DispatchQueue(label: "origin-trace.agent.cli-input")
  private let readerDone = DispatchSemaphore(value: 0)
  private var finished = false
  private var inputClosed = false
  private var errorTail = Data()

  init(
    executable: URL, arguments: [String], environment: [String: String], directory: URL,
    onLine: @escaping @Sendable (Data) -> Void,
    onExit: @escaping @Sendable (_ status: Int32, _ errors: String) -> Void
  ) throws {
    let spawned = try Self.spawn(executable, arguments, environment, directory)
    pid = spawned.pid
    inputFD = spawned.input
    let output = spawned.output, errors = spawned.errors
    Thread.detachNewThread { [self] in
      readLines(output, onLine: onLine)
      readerDone.signal()
    }
    Thread.detachNewThread { [self] in readErrors(errors) }
    Thread.detachNewThread { [self] in
      var status: Int32 = 0
      while waitpid(pid, &status, 0) < 0 && errno == EINTR {}
      // A grandchild that kept stdout open must not hold the exit back.
      _ = readerDone.wait(timeout: .now() + 2)
      lock.lock()
      finished = true
      let tail = String(decoding: errorTail, as: UTF8.self)
      lock.unlock()
      closeInput()
      let code = status & 0x7f == 0 ? (status >> 8) & 0xff : 128 + (status & 0x7f)
      onExit(code, tail)
    }
  }

  var isFinished: Bool { lock.lock(); defer { lock.unlock() }; return finished }

  private static func spawn(_ executable: URL, _ arguments: [String], _ environment: [String: String], _ directory: URL)
    throws -> (pid: pid_t, input: Int32, output: Int32, errors: Int32)
  {
    var input: [Int32] = [-1, -1], output: [Int32] = [-1, -1], errors: [Int32] = [-1, -1]
    guard pipe(&input) == 0 else { throw AgentFailure(message: "Could not create a pipe for the CLI.") }
    guard pipe(&output) == 0 else {
      input.forEach { close($0) }
      throw AgentFailure(message: "Could not create a pipe for the CLI.")
    }
    guard pipe(&errors) == 0 else {
      (input + output).forEach { close($0) }
      throw AgentFailure(message: "Could not create a pipe for the CLI.")
    }
    // The parent's ends must not leak into other children, or their EOF never comes.
    for fd in [input[1], output[0], errors[0]] { _ = fcntl(fd, F_SETFD, FD_CLOEXEC) }
    // A child that has exited must surface as a failed write, not SIGPIPE.
    _ = fcntl(input[1], F_SETNOSIGPIPE, 1)
    var actions: posix_spawn_file_actions_t?
    posix_spawn_file_actions_init(&actions)
    defer { posix_spawn_file_actions_destroy(&actions) }
    posix_spawn_file_actions_adddup2(&actions, input[0], 0)
    posix_spawn_file_actions_adddup2(&actions, output[1], 1)
    posix_spawn_file_actions_adddup2(&actions, errors[1], 2)
    // The _np form, because the app supports macOS 13; the other is macOS 26 only.
    posix_spawn_file_actions_addchdir_np(&actions, directory.path)
    var attributes: posix_spawnattr_t?
    posix_spawnattr_init(&attributes)
    defer { posix_spawnattr_destroy(&attributes) }
    // Its own group, so one signal reaches the CLI and every helper it starts;
    // CLOEXEC_DEFAULT leaves it no descriptor but the three pipes.
    let flags = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK
    posix_spawnattr_setflags(&attributes, Int16(flags))
    posix_spawnattr_setpgroup(&attributes, 0)
    var mask = sigset_t()
    sigemptyset(&mask)
    posix_spawnattr_setsigmask(&attributes, &mask)
    var defaults = sigset_t()
    sigemptyset(&defaults)
    for signal in [SIGPIPE, SIGINT, SIGTERM, SIGHUP, SIGQUIT, SIGCHLD] { sigaddset(&defaults, signal) }
    posix_spawnattr_setsigdefault(&attributes, &defaults)
    let argv: [UnsafeMutablePointer<CChar>?] = ([executable.path] + arguments).map { strdup($0) } + [nil]
    let envp: [UnsafeMutablePointer<CChar>?] = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
    defer {
      argv.forEach { free($0) }
      envp.forEach { free($0) }
    }
    var pid: pid_t = 0
    let status = posix_spawn(&pid, executable.path, &actions, &attributes, argv, envp)
    close(input[0])
    close(output[1])
    close(errors[1])
    guard status == 0 else {
      close(input[1])
      close(output[0])
      close(errors[0])
      throw AgentFailure(message: "\(executable.lastPathComponent) could not start: \(String(cString: strerror(status))).")
    }
    return (pid, input[1], output[0], errors[0])
  }

  private func readLines(_ fd: Int32, onLine: @Sendable (Data) -> Void) {
    defer { close(fd) }
    var buffer = Data()
    // What is left in the buffer holds no newline, so each chunk is searched
    // alone: a line of any length is scanned once, not again per chunk.
    var scanned = 0
    var chunk = [UInt8](repeating: 0, count: 64 * 1024)
    while true {
      let count = read(fd, &chunk, chunk.count)
      if count < 0 && errno == EINTR { continue }
      if count <= 0 { break }
      buffer.append(contentsOf: chunk[0..<count])
      var start = buffer.startIndex
      var from = buffer.index(start, offsetBy: scanned)
      while let newline = buffer[from...].firstIndex(of: 0x0A) {
        if newline > start { onLine(Data(buffer[start..<newline])) }
        start = buffer.index(after: newline)
        from = start
      }
      buffer.removeSubrange(buffer.startIndex..<start)
      scanned = buffer.count
    }
    if !buffer.isEmpty { onLine(buffer) }
  }

  private func readErrors(_ fd: Int32) {
    defer { close(fd) }
    var chunk = [UInt8](repeating: 0, count: 16 * 1024)
    while true {
      let count = read(fd, &chunk, chunk.count)
      if count < 0 && errno == EINTR { continue }
      if count <= 0 { return }
      lock.lock()
      errorTail.append(contentsOf: chunk[0..<count])
      if errorTail.count > 4096 { errorTail = errorTail.suffix(4096) }
      lock.unlock()
    }
  }

  // Writes stay off the main thread: a full pipe must not stall the window.
  func write(_ data: Data) {
    writes.async { [self] in
      lock.lock()
      let closed = inputClosed || finished
      lock.unlock()
      guard !closed else { return }
      data.withUnsafeBytes { raw in
        var offset = 0
        while offset < raw.count {
          let written = Darwin.write(inputFD, raw.baseAddress! + offset, raw.count - offset)
          if written < 0 && errno == EINTR { continue }
          if written <= 0 { return }
          offset += written
        }
      }
    }
  }

  func closeInput() {
    writes.async { [self] in
      lock.lock()
      let closed = inputClosed
      inputClosed = true
      lock.unlock()
      if !closed { close(inputFD) }
    }
  }

  // Asks politely, then guarantees the group and anything it started is gone.
  // Helpers a CLI moved to another group are found by parentage first, and
  // only then is its input closed: a CLI exits at the end of its input, and
  // launchd adopts its children, so a walk after that finds none of them.
  // A reaped leader's id may be reused, so its group is signaled only while it
  // has not been reaped. `force` is for app exit, which cannot wait a second.
  func terminate(force: Bool = false) {
    let family = Self.descendants(of: pid)
    let pid = self.pid
    let leaderAlive = !isFinished
    let signal = force ? SIGKILL : SIGTERM
    if leaderAlive { killpg(pid, signal) }
    for child in family { kill(child, signal) }
    closeInput()
    guard !force, leaderAlive || !family.isEmpty else { return }
    DispatchQueue.global().asyncAfter(deadline: .now() + 1) {
      if leaderAlive { killpg(pid, SIGKILL) }
      for child in family { kill(child, SIGKILL) }
    }
  }

  static func descendants(of root: pid_t) -> [pid_t] {
    var result: [pid_t] = []
    var queue = [root]
    while let parent = queue.popLast(), result.count < 512 {
      var buffer = [pid_t](repeating: 0, count: 256)
      let count = Int(proc_listchildpids(parent, &buffer, Int32(buffer.count * MemoryLayout<pid_t>.size)))
      guard count > 0 else { continue }
      for child in buffer.prefix(min(count, buffer.count)) where child > 0 && !result.contains(child) {
        result.append(child)
        queue.append(child)
      }
    }
    return result
  }

  // A short command (`claude auth status`, `grok models`, `grok inspect`):
  // bounded output, closed stdin, killed at the deadline. Cancelling the
  // caller's task kills it too, and a task cancelled before it starts never
  // starts it: data sharing turned off ends the CLI probes it allowed.
  static func run(
    _ executable: URL, _ arguments: [String], environment: [String: String], directory: URL, timeout: TimeInterval,
    input: Data? = nil, until: (@Sendable (Data) -> Bool)? = nil, outputLimit: Int = 4 * 1024 * 1024
  ) async -> (status: Int32, output: Data, errors: String)? {
    final class Collected: @unchecked Sendable {
      let lock = NSLock()
      var output = Data()
      var resumed = false
      var cancelled = false
      var process: AgentChildProcess?
    }
    let collected = Collected()
    return await withTaskCancellationHandler {
      await withCheckedContinuation { continuation in
        let finish: @Sendable (Int32, String) -> Void = { status, errors in
          collected.lock.lock()
          guard !collected.resumed else { collected.lock.unlock(); return }
          collected.resumed = true
          let output = collected.output
          collected.lock.unlock()
          continuation.resume(returning: status < 0 ? nil : (status, output, errors))
        }
        collected.lock.lock()
        let cancelledFirst = collected.cancelled
        collected.lock.unlock()
        guard !cancelledFirst else { finish(-1, ""); return }
        do {
          let process = try AgentChildProcess(
            executable: executable, arguments: arguments, environment: environment, directory: directory,
            onLine: { line in
              collected.lock.lock()
              if collected.output.count + line.count < outputLimit {
                collected.output.append(line)
                collected.output.append(0x0A)
              }
              collected.lock.unlock()
              if until?(line) == true {
                collected.lock.lock()
                let process = collected.process
                collected.lock.unlock()
                finish(0, "")
                process?.terminate()
              }
            },
            onExit: { status, errors in finish(status, errors) })
          collected.lock.lock()
          collected.process = process
          let cancelled = collected.cancelled
          collected.lock.unlock()
          // Cancelled while it was being started: it ends before it can work.
          if cancelled {
            process.terminate(force: true)
            finish(-1, "")
            return
          }
          if let input { process.write(input) }
          if until == nil { process.closeInput() }
          DispatchQueue.global().asyncAfter(deadline: .now() + timeout) {
            finish(-1, "")
            process.terminate()
          }
        } catch {
          finish(-1, "")
        }
      }
    } onCancel: {
      collected.lock.lock()
      collected.cancelled = true
      let process = collected.process
      collected.lock.unlock()
      process?.terminate(force: true)
    }
  }
}
