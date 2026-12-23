#!/bin/sh
# Runs the script beside the link this was started through. The programs the
# tests stand in for are links to this one file: macOS checks a newly written
# program before its first run, one program at a time, so beside a build that
# links tests a new script waited tens of seconds to start.
# shellcheck source=/dev/null
. "$0.sh"
