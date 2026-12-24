use clap::Parser;
use origin_trace_backend::{
    filter_lists,
    native_probe_file::{self, NativeProbeFile},
};
use std::path::PathBuf;
#[derive(Parser)]
#[command(about = "Analyze captured JavaScript and WebAssembly for VM candidates")]
struct Options {
    #[arg(long, required_unless_present_any = ["prepare", "check_filter_lists", "lock_descriptor"])]
    artifacts: Option<PathBuf>,
    #[arg(long, required_unless_present_any = ["prepare", "check_filter_lists", "lock_descriptor"])]
    events: Option<PathBuf>,
    #[arg(long)]
    output: Option<PathBuf>,
    /// Go on: analyze again each time the artifacts change, without analyzing a
    /// content twice, until this process, which started the analyzer, ends or
    /// stops it with SIGTERM. Then it analyzes what came since, and exits. The
    /// live session launcher uses this.
    #[arg(long, value_name = "OWNER_PID", requires_all = ["artifacts", "events"], conflicts_with = "output")]
    follow: Option<i32>,
    /// Instead of analyzing, check a native probe file and write the one
    /// spelling Brave accepts to --output. The live session launcher uses this.
    #[arg(long, value_enum, requires_all = ["input", "output"], conflicts_with_all = ["artifacts", "events"])]
    prepare: Option<NativeProbeFile>,
    #[arg(long, requires = "prepare")]
    input: Option<PathBuf>,
    /// Instead of analyzing, check that Brave would block by a prepared folder
    /// of filter lists in the profile --filter-profile, and print how many
    /// custom filters and how many subscribed lists that profile adds. The live
    /// session launcher uses this.
    #[arg(long, value_name = "FOLDER", requires = "filter_profile", conflicts_with_all = ["artifacts", "events", "prepare"])]
    check_filter_lists: Option<PathBuf>,
    #[arg(long, value_name = "FOLDER", requires = "check_filter_lists")]
    filter_profile: Option<PathBuf>,
    /// Instead of analyzing, lock the file this descriptor holds open. The lock
    /// lasts until whoever opened it closes it, the way a crash does too. Exits
    /// 75 while another process holds it. The live session launcher uses this:
    /// macOS 13 has no lockf(1).
    #[arg(long, value_name = "NUMBER", conflicts_with_all = ["artifacts", "events", "prepare", "check_filter_lists"])]
    lock_descriptor: Option<i32>,
}
/// `EX_TEMPFAIL` of sysexits.h, which lockf(1) answers with too.
const BUSY: i32 = 75;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    origin_trace_backend::javascript_worker_entry();
    let options = Options::parse();
    // The launcher puts what these print on standard error in its own message.
    if let (Some(folder), Some(profile)) = (&options.check_filter_lists, &options.filter_profile) {
        match filter_lists::check(folder, profile) {
            Ok(own) => println!("{} {}", own.custom_filters, own.subscribed_lists),
            Err(cause) => {
                eprintln!("{cause}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if let Some(descriptor) = options.lock_descriptor {
        if unsafe { libc::flock(descriptor, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                std::process::exit(BUSY);
            }
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let (Some(kind), Some(input), Some(output)) =
        (options.prepare, &options.input, &options.output)
    {
        // The launcher puts this line after the setting that named the file.
        if let Err(cause) = native_probe_file::prepare(kind, input, output) {
            eprintln!("{cause}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let (Some(artifacts), Some(events)) = (&options.artifacts, &options.events) else {
        unreachable!("clap requires both without --prepare and the launcher's other checks");
    };
    #[cfg(unix)]
    if let Some(owner) = options.follow {
        return Ok(origin_trace_backend::vm::follow(artifacts, events, owner)?);
    }
    let analysis = origin_trace_backend::vm::store_analysis(artifacts, events)?;
    // Copied as a stream: a long session's document is larger than memory.
    if let Some(path) = options.output {
        let mut output = std::io::BufWriter::new(std::fs::File::create(path)?);
        std::io::copy(&mut analysis.reader(), &mut output)?;
        std::io::Write::flush(&mut output)?;
    }
    Ok(())
}

#[cfg(test)]
origin_trace_backend::javascript_worker_test_entry!();
