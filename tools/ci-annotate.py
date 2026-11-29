"""Run a build or test command and pass its output through unchanged.

Under GitHub Actions a failure is also reported as error annotations that
carry the compiler or test errors and the end of the log, so the cause is
readable from the check run without downloading the full job log.

    python3 tools/ci-annotate.py --title kernel-build -- rustc ...
"""
import os
import subprocess
import sys

CHUNK = 12000
PARTS = 4
KEEP = 6000


def escape(text, property=False):
    text = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    if property:
        text = text.replace(":", "%3A").replace(",", "%2C")
    return text


def summary(lines):
    """The error blocks first, then the last lines of output."""
    picked = []
    budget = 0
    for index, line in enumerate(lines):
        if line.startswith(("error", "thread '", "Traceback", "AssertionError", "RuntimeError")) or "panicked at" in line:
            block = lines[index:index + 16]
            picked.extend(block)
            picked.append("")
            budget += len(block)
            if budget > 160:
                break
    picked.append("----- last lines -----")
    picked.extend(lines[-50:])
    return "\n".join(picked)


def main():
    args = sys.argv[1:]
    title = "command failed"
    if args[:1] == ["--title"]:
        title, args = args[1], args[2:]
    if args[:1] == ["--"]:
        args = args[1:]
    process = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    lines = []
    for raw in process.stdout:
        sys.stdout.buffer.write(raw)
        sys.stdout.buffer.flush()
        lines.append(raw.decode("utf-8", "replace").rstrip("\r\n"))
        if len(lines) > KEEP:
            del lines[: KEEP // 4]
    code = process.wait()
    if code != 0 and os.environ.get("GITHUB_ACTIONS") == "true":
        report = summary(lines)
        parts = [report[i:i + CHUNK] for i in range(0, len(report), CHUNK)][:PARTS]
        for number, part in enumerate(parts, 1):
            name = escape(f"{title} {number}/{len(parts)}", property=True)
            print(f"::error title={name}::{escape(part)}", flush=True)
    return code


if __name__ == "__main__":
    raise SystemExit(main())
