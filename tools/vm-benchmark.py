#!/usr/bin/env python3
"""A scored benchmark of taking apart virtual machines in pages we own.

See tools/vm_benchmark/README.md. Everything but `score` needs downloads or a
browser and writes outside the repository.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys
import tempfile

from vm_benchmark import capture, corpus, score
from vm_benchmark.serve import Server

BRAVE = Path.home() / "reb-v0.6.0/Brave Browser Development.app"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    verbs = parser.add_subparsers(dest="verb", required=True)
    fetch = verbs.add_parser("fetch", help="download the pinned tools")
    fetch.add_argument("--deps", type=Path, required=True)
    build = verbs.add_parser("build", help="make the pages, and compare or rewrite the answers")
    build.add_argument("--deps", type=Path, required=True)
    build.add_argument("--out", type=Path, required=True)
    build.add_argument("--write-answers", action="store_true")
    serve = verbs.add_parser("serve", help="serve one case's page")
    make = verbs.add_parser("capture", help="make one stored session of one case, or of all")
    for command in (serve, make):
        command.add_argument("case", choices=[*corpus.BY_ID, *(["all"] if command is make else [])])
        command.add_argument("--pages", type=Path, required=True, help="the --out of `build`, its pages folder")
    serve.add_argument("--port", type=int, default=0)
    make.add_argument("--out", type=Path, required=True)
    make.add_argument("--brave", type=Path, default=BRAVE, help="the browser build to capture with")
    make.add_argument("--complete-recording", action="store_true", help="for a build that has the recorder")
    look = verbs.add_parser("open", help="serve one stored session to the read tools")
    look.add_argument("session", type=Path)
    grade = verbs.add_parser("score", help="score a solver answer file")
    grade.add_argument("answer", type=Path)
    grade.add_argument("--captures", type=Path, help="the records folder of `capture`")
    arguments = parser.parse_args()

    if arguments.verb == "fetch":
        corpus.fetch(arguments.deps)
    elif arguments.verb == "build":
        out = arguments.out.resolve()
        if out.is_relative_to(Path(__file__).resolve().parents[1]):
            parser.error("choose an output folder outside the repository")
        answers = corpus.build(arguments.deps.resolve(), out)
        if arguments.write_answers:
            corpus.write_answers(answers)
            print(f"wrote {len(answers)} answers and the pages in {out}")
        else:
            differing = [name for name, answer in answers.items()
                         if json.loads(json.dumps(answer)) != corpus.answer_of(corpus.BY_ID[name])]
            print(f"pages in {out}; " + (f"answers differ from the committed ones: {', '.join(differing)}"
                                         if differing else "answers match the committed ones"))
            return 1 if differing else 0
    elif arguments.verb == "serve":
        server = Server(arguments.pages / arguments.case, arguments.port)
        print(server.url, flush=True)
        server.serve_forever()
    elif arguments.verb == "capture":
        for case in corpus.CASES if arguments.case == "all" else [corpus.BY_ID[arguments.case]]:
            record = capture.capture(case, arguments.pages, arguments.out.resolve(), arguments.brave,
                                     arguments.complete_recording)
            print(json.dumps(record))
    elif arguments.verb == "open":
        return capture.open_session(arguments.session.resolve())
    else:
        try:
            document = score.load(arguments.answer.read_text())
        except (OSError, UnicodeError, score.Malformed) as error:
            print(f"not scored: {error}", file=sys.stderr)
            return 2
        print(score.show(score.score(document, arguments.captures)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
