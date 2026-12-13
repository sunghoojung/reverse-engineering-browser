#!/usr/bin/env python3
"""Exercise the real C++ console transport; --browser also exercises Blink/V8.

The fake browser mode is an explicitly synthetic wire fixture for HTTP/UI tests,
not evidence that the browser overlay compiled or executed JavaScript.
"""

import argparse
from pathlib import Path
import sys

from native_console_check.agent import check_agent_iframes
from native_console_check.backend import check_backend
from native_console_check.fake_browser import fake_browser
from native_console_check.transport import check


def main():
    if "--reb-native-console" in sys.argv:
        return fake_browser(sys.argv[1:])
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="build/reb-console")
    parser.add_argument("--backend", help="Also exercise the public HTTP API with the synthetic browser peer")
    parser.add_argument("--browser", help="Rebuilt custom Brave executable; enables actual renderer execution checks")
    arguments = parser.parse_args()
    binary = str(Path(arguments.binary).resolve())
    check(binary, arguments.browser)
    if arguments.backend:
        check_backend(binary, str(Path(arguments.backend).resolve()))
        check_agent_iframes(binary, str(Path(arguments.backend).resolve()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
