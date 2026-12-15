#!/usr/bin/env bash
#
# Builds (and optionally tests or runs) Gerber Viewer on macOS and Linux.
# By default, builds all versions (Debug and Release across all detected toolchains).
#
# Examples:
#   ./build.sh
#       Builds Debug and Release across all detected toolchains
#       (macOS: llvm, apple; Linux: gcc, clang).
#   ./build.sh --test
#       Builds all versions and runs CTest on each.
#   ./build.sh -c Release -t auto --run
#       Builds Release with the preferred toolchain and launches gerber_viewer.
#   ./build.sh -c Debug,Release -t apple --test
#       Builds Debug and Release with Apple Clang and runs CTest.
#   ./build.sh --list
#       Lists detected toolchains and planned builds without building.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OS_NAME="$(uname -s)"

CONFIGS_RAW=()
TOOLCHAINS_RAW=()
TARGETS=()
RUN_TESTS=0
RUN_APP=0
CLEAN=0
ENABLE_ASAN=0
ENABLE_TSAN=0
STATIC_RUNTIME=0
KEEP_GOING=0
LIST_ONLY=0
RUN_ARGS=()

usage() {
    cat <<'EOF'
Usage: ./build.sh [options] [-- <run-args...>]

By default, builds Debug and Release across all detected toolchains on this host:
  macOS : llvm (Homebrew LLVM), apple (/usr/bin/clang)
  Linux : gcc, clang

Options:
  -c, --config <cfg>      Config(s): All, Debug, Release, RelWithDebInfo
                          (repeatable or comma-separated; default: All -> Debug,Release)
  -t, --toolchain <tc>    Toolchain(s): all, auto, apple, llvm (macOS) or all, auto, gcc, clang (Linux)
                          (repeatable or comma-separated; default: all)
      --target <name>     CMake target to build (repeatable; default: gerber_viewer)
      --test              Also build test targets (gerber_lib_tests, i18n_tests) and run CTest
  -r, --run               Launch gerber_viewer after building (prefers Release if multiple built)
      --asan              Configure with -DENABLE_ASAN=ON
      --tsan              Configure with -DENABLE_TSAN=ON
      --static-runtime    Configure with -DSTATIC_RUNTIME=ON
      --clean             Remove build directory before configuring
      --keep-going        Continue building remaining versions if one fails
      --list              Print detected toolchains and planned builds, then exit
  -h, --help              Show this help message
EOF
}

split_and_append() {
    local input="$1"
    local arr_name="$2"
    local IFS=','
    local parts=()
    read -r -a parts <<< "$input"
    for p in "${parts[@]}"; do
        [[ -n "$p" ]] && eval "${arr_name}+=(\"\$p\")"
    done
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        -c|--config)
            [[ $# -ge 2 ]] || { echo "Error: $1 requires a value" >&2; exit 1; }
            split_and_append "$2" CONFIGS_RAW
            shift 2
            ;;
        -t|--toolchain)
            [[ $# -ge 2 ]] || { echo "Error: $1 requires a value" >&2; exit 1; }
            split_and_append "$2" TOOLCHAINS_RAW
            shift 2
            ;;
        --target)
            [[ $# -ge 2 ]] || { echo "Error: $1 requires a value" >&2; exit 1; }
            TARGETS+=("$2")
            shift 2
            ;;
        --test)
            RUN_TESTS=1
            shift
            ;;
        -r|--run)
            RUN_APP=1
            shift
            ;;
        --asan)
            ENABLE_ASAN=1
            shift
            ;;
        --tsan)
            ENABLE_TSAN=1
            shift
            ;;
        --static-runtime)
            STATIC_RUNTIME=1
            shift
            ;;
        --clean)
            CLEAN=1
            shift
            ;;
        --keep-going)
            KEEP_GOING=1
            shift
            ;;
        --list)
            LIST_ONLY=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --)
            shift
            RUN_ARGS=("$@")
            break
            ;;
        *)
            echo "Error: Unknown option '$1'" >&2
            usage >&2
            exit 1
            ;;
    esac
done

# Defaults: build all versions (Debug + Release across all detected toolchains)
if [[ ${#CONFIGS_RAW[@]} -eq 0 ]]; then
    CONFIGS_RAW=("All")
fi
if [[ ${#TOOLCHAINS_RAW[@]} -eq 0 ]]; then
    TOOLCHAINS_RAW=("all")
fi

array_contains() {
    local needle="$1"
    shift
    for item in "$@"; do
        [[ "$item" == "$needle" ]] && return 0
    done
    return 1
}

# Validate and expand configs
CONFIGS=()
for c in "${CONFIGS_RAW[@]}"; do
    case "$c" in
        All|all)
            for d in Debug Release; do
                if [[ ${#CONFIGS[@]} -eq 0 ]] || ! array_contains "$d" "${CONFIGS[@]}"; then
                    CONFIGS+=("$d")
                fi
            done
            ;;
        Debug|Release|RelWithDebInfo)
            if [[ ${#CONFIGS[@]} -eq 0 ]] || ! array_contains "$c" "${CONFIGS[@]}"; then
                CONFIGS+=("$c")
            fi
            ;;
        *)
            echo "Error: Invalid config '$c' (expected All, Debug, Release, or RelWithDebInfo)" >&2
            exit 1
            ;;
    esac
done

# Locate Homebrew LLVM on macOS
find_homebrew_llvm() {
    local prefix=""
    if command -v brew >/dev/null 2>&1; then
        prefix="$(brew --prefix llvm 2>/dev/null || true)"
    fi
    for candidate in "$prefix" "/opt/homebrew/opt/llvm" "/usr/local/opt/llvm"; do
        if [[ -n "$candidate" && -x "$candidate/bin/clang++" ]]; then
            echo "$candidate/bin"
            return 0
        fi
    done
    return 1
}

# Detect available toolchains for current OS
LLVM_BIN=""
HAS_LLVM=0
HAS_APPLE=0
HAS_GCC=0
HAS_CLANG=0

if [[ "$OS_NAME" == "Darwin" ]]; then
    if LLVM_BIN="$(find_homebrew_llvm)"; then
        HAS_LLVM=1
    fi
    if [[ -x "/usr/bin/clang++" ]]; then
        HAS_APPLE=1
    fi
else
    if command -v gcc >/dev/null 2>&1 && command -v g++ >/dev/null 2>&1; then
        HAS_GCC=1
    fi
    if command -v clang >/dev/null 2>&1 && command -v clang++ >/dev/null 2>&1; then
        HAS_CLANG=1
    fi
fi

# Validate and expand toolchains
TOOLCHAINS=()
for tc in "${TOOLCHAINS_RAW[@]}"; do
    if [[ "$OS_NAME" == "Darwin" ]]; then
        case "$tc" in
            all)
                if [[ $HAS_LLVM -eq 1 ]] && { [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "llvm" "${TOOLCHAINS[@]}"; }; then
                    TOOLCHAINS+=("llvm")
                fi
                if [[ $HAS_APPLE -eq 1 ]] && { [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "apple" "${TOOLCHAINS[@]}"; }; then
                    TOOLCHAINS+=("apple")
                fi
                ;;
            auto)
                preferred="apple"
                [[ $HAS_LLVM -eq 1 ]] && preferred="llvm"
                if [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "$preferred" "${TOOLCHAINS[@]}"; then
                    TOOLCHAINS+=("$preferred")
                fi
                ;;
            llvm|apple)
                if [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "$tc" "${TOOLCHAINS[@]}"; then
                    TOOLCHAINS+=("$tc")
                fi
                ;;
            *)
                echo "Error: Invalid macOS toolchain '$tc' (expected all, auto, llvm, or apple)" >&2
                exit 1
                ;;
        esac
    else
        case "$tc" in
            all)
                if [[ $HAS_GCC -eq 1 ]] && { [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "gcc" "${TOOLCHAINS[@]}"; }; then
                    TOOLCHAINS+=("gcc")
                fi
                if [[ $HAS_CLANG -eq 1 ]] && { [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "clang" "${TOOLCHAINS[@]}"; }; then
                    TOOLCHAINS+=("clang")
                fi
                ;;
            auto)
                preferred="gcc"
                [[ $HAS_GCC -eq 0 && $HAS_CLANG -eq 1 ]] && preferred="clang"
                if [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "$preferred" "${TOOLCHAINS[@]}"; then
                    TOOLCHAINS+=("$preferred")
                fi
                ;;
            gcc|clang)
                if [[ ${#TOOLCHAINS[@]} -eq 0 ]] || ! array_contains "$tc" "${TOOLCHAINS[@]}"; then
                    TOOLCHAINS+=("$tc")
                fi
                ;;
            *)
                echo "Error: Invalid Linux toolchain '$tc' (expected all, auto, gcc, or clang)" >&2
                exit 1
                ;;
        esac
    fi
done

if [[ ${#TOOLCHAINS[@]} -eq 0 ]]; then
    echo "Error: No supported C++ toolchains detected on ${OS_NAME}." >&2
    exit 1
fi

if [[ ${#TARGETS[@]} -eq 0 ]]; then
    TARGETS=("gerber_viewer")
fi

if [[ $RUN_TESTS -eq 1 ]]; then
    for test_target in gerber_lib_tests i18n_tests; do
        if ! array_contains "$test_target" "${TARGETS[@]}"; then
            TARGETS+=("$test_target")
        fi
    done
fi

SUFFIX=""
[[ $ENABLE_ASAN -eq 1 ]] && SUFFIX="${SUFFIX}-asan"
[[ $ENABLE_TSAN -eq 1 ]] && SUFFIX="${SUFFIX}-tsan"

if [[ $LIST_ONLY -eq 1 ]]; then
    echo "Detected toolchains (${OS_NAME}):"
    if [[ "$OS_NAME" == "Darwin" ]]; then
        echo "  llvm  : $([[ $HAS_LLVM -eq 1 ]] && echo "available (${LLVM_BIN})" || echo "not found")"
        echo "  apple : $([[ $HAS_APPLE -eq 1 ]] && echo "available (/usr/bin/clang)" || echo "not found")"
    else
        echo "  gcc   : $([[ $HAS_GCC -eq 1 ]] && command -v g++ || echo "not found")"
        echo "  clang : $([[ $HAS_CLANG -eq 1 ]] && command -v clang++ || echo "not found")"
    fi
    echo ""
    echo "Planned builds ($(( ${#TOOLCHAINS[@]} * ${#CONFIGS[@]} ))):"
    for tc in "${TOOLCHAINS[@]}"; do
        for cfg in "${CONFIGS[@]}"; do
            cfg_lower="$(printf '%s' "$cfg" | tr '[:upper:]' '[:lower:]')"
            echo "  cmake-build-${cfg_lower}-${tc}${SUFFIX}  [${cfg} / ${tc}]"
        done
    done
    exit 0
fi

# Prefer Ninja when available, otherwise fall back to Unix Makefiles
GENERATOR="Unix Makefiles"
if command -v ninja >/dev/null 2>&1; then
    GENERATOR="Ninja"
fi

SUMMARY_LINES=()
RUN_CANDIDATE=""
FAILURES=0

build_one() {
    local cfg="$1"
    local tc="$2"

    local cc_compiler=""
    local cxx_compiler=""
    if [[ "$OS_NAME" == "Darwin" ]]; then
        if [[ "$tc" == "llvm" ]]; then
            if [[ $HAS_LLVM -eq 0 ]]; then
                echo "Error: Could not locate Homebrew LLVM (install with 'brew install llvm' or use '-t apple')." >&2
                return 1
            fi
            cc_compiler="${LLVM_BIN}/clang"
            cxx_compiler="${LLVM_BIN}/clang++"
        else
            cc_compiler="/usr/bin/clang"
            cxx_compiler="/usr/bin/clang++"
        fi
    else
        if [[ "$tc" == "clang" ]]; then
            command -v clang++ >/dev/null 2>&1 || { echo "Error: clang++ not found on PATH." >&2; return 1; }
            cc_compiler="$(command -v clang)"
            cxx_compiler="$(command -v clang++)"
        else
            command -v g++ >/dev/null 2>&1 || { echo "Error: g++ not found on PATH." >&2; return 1; }
            cc_compiler="$(command -v gcc)"
            cxx_compiler="$(command -v g++)"
        fi
    fi

    local cfg_lower
    cfg_lower="$(printf '%s' "$cfg" | tr '[:upper:]' '[:lower:]')"
    local build_dir_name="cmake-build-${cfg_lower}-${tc}${SUFFIX}"
    local build_dir="${ROOT_DIR}/${build_dir_name}"

    echo ""
    echo "============================================================"
    echo " [${cfg} / ${tc}] ${build_dir_name}"
    echo "============================================================"

    if [[ $CLEAN -eq 1 && -d "$build_dir" ]]; then
        echo "Cleaning ${build_dir_name}..."
        rm -rf "$build_dir"
    fi

    if [[ ! -f "${build_dir}/CMakeCache.txt" ]]; then
        echo "Configuring ${build_dir_name} (${tc}, ${GENERATOR})..."
        local cmake_args=(
            -S "$ROOT_DIR"
            -B "$build_dir"
            -G "$GENERATOR"
            "-DCMAKE_BUILD_TYPE=${cfg}"
            "-DCMAKE_C_COMPILER=${cc_compiler}"
            "-DCMAKE_CXX_COMPILER=${cxx_compiler}"
        )
        if [[ "$OS_NAME" == "Darwin" ]]; then
            cmake_args+=(
                "-DCMAKE_OBJC_COMPILER=${cc_compiler}"
                "-DCMAKE_OBJCXX_COMPILER=${cxx_compiler}"
            )
        fi
        [[ $ENABLE_ASAN -eq 1 ]] && cmake_args+=("-DENABLE_ASAN=ON")
        [[ $ENABLE_TSAN -eq 1 ]] && cmake_args+=("-DENABLE_TSAN=ON")
        [[ $STATIC_RUNTIME -eq 1 ]] && cmake_args+=("-DSTATIC_RUNTIME=ON")
        cmake "${cmake_args[@]}"
    fi

    echo "Building ${TARGETS[*]} in ${build_dir_name}..."
    cmake --build "$build_dir" --parallel --target "${TARGETS[@]}"

    if [[ $RUN_TESTS -eq 1 ]]; then
        echo "Running CTest in ${build_dir_name}..."
        ctest --test-dir "$build_dir" --output-on-failure
    fi

    local bundle_path="${build_dir}/gerber_viewer/gerber_viewer.app"
    local exe_path=""
    if [[ -d "$bundle_path" ]]; then
        exe_path="${bundle_path}/Contents/MacOS/gerber_viewer"
        echo "Built: ${bundle_path}"
    else
        exe_path="${build_dir}/gerber_viewer/gerber_viewer"
        echo "Built: ${exe_path}"
    fi

    if [[ "$cfg" == "Release" || -z "$RUN_CANDIDATE" ]]; then
        RUN_CANDIDATE="$exe_path"
    fi
}

for tc in "${TOOLCHAINS[@]}"; do
    for cfg in "${CONFIGS[@]}"; do
        start_ts=$SECONDS
        if build_one "$cfg" "$tc"; then
            elapsed=$(( SECONDS - start_ts ))
            SUMMARY_LINES+=("$(printf '%-14s %-8s PASS (%ds)' "$cfg" "$tc" "$elapsed")")
        else
            elapsed=$(( SECONDS - start_ts ))
            FAILURES=$(( FAILURES + 1 ))
            SUMMARY_LINES+=("$(printf '%-14s %-8s FAIL (%ds)' "$cfg" "$tc" "$elapsed")")
            if [[ $KEEP_GOING -eq 0 ]]; then
                break 2
            fi
        fi
    done
done

if [[ ${#SUMMARY_LINES[@]} -gt 1 || $FAILURES -gt 0 ]]; then
    echo ""
    echo "Build Summary:"
    printf '%s\n' "${SUMMARY_LINES[@]}"
fi

if [[ $FAILURES -gt 0 ]]; then
    exit 1
fi

if [[ $RUN_APP -eq 1 && -n "$RUN_CANDIDATE" ]]; then
    echo "Launching ${RUN_CANDIDATE}..."
    if [[ ${#RUN_ARGS[@]} -gt 0 ]]; then
        "$RUN_CANDIDATE" "${RUN_ARGS[@]}"
    else
        "$RUN_CANDIDATE"
    fi
fi
