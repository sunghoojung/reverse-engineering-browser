use clap::Parser;
use origin_trace_backend::native_probe_file::{self, NativeProbeFile};
use std::path::PathBuf;
#[derive(Parser)]
#[command(about = "Analyze captured JavaScript and WebAssembly for VM candidates")]
struct Options {
    #[arg(long, required_unless_present_any = ["prepare", "check_filter_catalog"])]
    artifacts: Option<PathBuf>,
    #[arg(long, required_unless_present_any = ["prepare", "check_filter_catalog"])]
    events: Option<PathBuf>,
    #[arg(long)]
    output: Option<PathBuf>,
    /// Instead of analyzing, check a native probe file and write the one
    /// spelling Brave accepts to --output. The live session launcher uses this.
    #[arg(long, value_enum, requires_all = ["input", "output"], conflicts_with_all = ["artifacts", "events"])]
    prepare: Option<NativeProbeFile>,
    #[arg(long, requires = "prepare")]
    input: Option<PathBuf>,
    /// Instead of analyzing, exit 0 when Brave's catalog of filter lists
    /// enables --filter-list. The live session launcher uses this.
    #[arg(long, value_name = "FILE", requires = "filter_list", conflicts_with_all = ["artifacts", "events", "prepare"])]
    check_filter_catalog: Option<PathBuf>,
    #[arg(long, value_name = "COMPONENT", requires = "check_filter_catalog")]
    filter_list: Option<String>,
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    origin_trace_backend::javascript_worker_entry();
    let options = Options::parse();
    if let (Some(catalog), Some(component)) = (&options.check_filter_catalog, &options.filter_list)
    {
        if !origin_trace_backend::filter_catalog::enables(catalog, component)? {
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
        unreachable!("clap requires both without --prepare or --check-filter-catalog");
    };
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
