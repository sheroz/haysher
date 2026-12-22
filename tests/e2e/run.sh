#!/usr/bin/env bash
# Runs the end-to-end suite, which CI leaves out: it builds the release binaries and the Docker images first,
# so no test's setup builds anything within its time limit, sets up .venv when it is missing, and runs pytest
# with the binary it built. Needs Docker with Compose, Python 3.14 or newer, and a Rust toolchain.
#
#   tests/e2e/run.sh                      the default run, with 2 workers
#   tests/e2e/run.sh -n 4                 more workers; any pytest option goes on the end
#   tests/e2e/run.sh tests/e2e/test_pplns.py::test_name
#   tests/e2e/run.sh -m load              a marked group in place of the default run
#
# E2E_JOBS sets cargo's build jobs, and the fixed-target node's, for a host that runs hot; cargo's default
# otherwise, and 2 for the node. E2E_PYTHON names the Python that makes .venv, such as python3.14 where python3
# is older; python3 by default.
#
# Each run leaves its console log and JUnit report in results/e2e, named by its start time, and record.py adds its
# verdict and figures to the history in the directory HAYSHER_E2E_HISTORY names, results/e2e by default. That
# setting comes from the environment, then from run.env beside this script (see run.env.example).
set -euo pipefail

cd "$(dirname "$0")/../.."

results=results/e2e
history=${HAYSHER_E2E_HISTORY:-}
if [[ -z $history && -f tests/e2e/run.env ]]; then
  source tests/e2e/run.env
  history=${HAYSHER_E2E_HISTORY:-}
fi
history=${history:-$results}

# The suite needs Python 3.14: some tests fail on older releases. Checked first, before anything builds.
python=${E2E_PYTHON:-python3}
if [[ -x .venv/bin/python ]]; then
  python=.venv/bin/python
fi
if ! "$python" -c 'import sys; sys.exit(sys.version_info < (3, 14))'; then
  echo "error: $("$python" --version 2>&1) is too old: the suite needs Python 3.14 or newer." >&2
  echo "Install it, delete .venv if it exists, and set E2E_PYTHON, such as E2E_PYTHON=python3.14." >&2
  exit 1
fi

jobs=()
if [[ -n ${E2E_JOBS:-} ]]; then
  jobs=(-j "$E2E_JOBS")
fi
cargo build --release --locked --workspace "${jobs[@]}"
docker compose -f tests/e2e/docker-compose.yml build --quiet
# The fixed-target node builds Bitcoin Core from source: many minutes the first time, with E2E_JOBS compiler
# jobs, 2 by default.
JOBS=${E2E_JOBS:-2} docker compose -f tests/e2e/docker-compose.fixedbits.yml build --quiet
docker compose -f tests/e2e/docker-compose.sri.yml build --quiet

if [[ ! -x .venv/bin/python ]]; then
  "$python" -m venv .venv
fi
.venv/bin/pip install --quiet -r tests/e2e/requirements.txt

# The whole suite unless the arguments name tests of their own.
targets=(tests/e2e)
for arg in "$@"; do
  if [[ $arg == tests/* ]]; then
    targets=()
  fi
done

mkdir -p "$results"
run=$(date +%Y%m%d-%H%M%S)
log=$results/$run.log
report=$results/$run.xml
export HAYSHER_BIN=$PWD/target/release/haysher
# Through the pipe, pytest keeps the terminal's colours and width; record.py takes the colours out of the log.
colour=auto
if [[ -t 1 ]]; then
  colour=yes
  COLUMNS=$(tput cols 2>/dev/null) && export COLUMNS
fi
# The record gives the workers with the arguments, as timings depend on them.
args=$*
if [[ " $args" != *" -n"* ]]; then
  args="-n 2${args:+ $args}"
fi
# Ctrl-C stops pytest, while tee and this script stay to write its last lines and record the run.
trap : INT
set +e
.venv/bin/pytest "${targets[@]}" --color="$colour" -n 2 "$@" --junitxml="$report" 2>&1 | tee -i "$log"
status=${PIPESTATUS[0]}
.venv/bin/python tests/e2e/record.py --run "$run" --status "$status" --args="$args" \
  --version "$("$HAYSHER_BIN" --version | cut -d' ' -f2)" --log "$log" --report "$report" --history "$history" ||
  echo "error: the run could not be recorded" >&2
exit "$status"
