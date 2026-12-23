#!/usr/bin/env bash
# OMA Real Search AppImage build script (Ubuntu / Arch Linux)
# Usage:
#   ./build-appimage.sh              build only
#   ./build-appimage.sh --install    build, then install into ~/.local
#   ./build-appimage.sh --install-deps   install build packages first (apt/pacman)
# Adapted from the BuffloExplorer script: finds the real cargo target dir,
# only picks OMARealSearch_*.AppImage, and installs without FUSE/strip issues.
set -euo pipefail
umask 022
cd "$(dirname "$0")"

INSTALL=0
INSTALL_DEPS=0
NO_DEFAULT=""
for arg in "$@"; do
  case "$arg" in
    --install) INSTALL=1 ;;
    --install-deps) INSTALL_DEPS=1 ;;
    --no-default) NO_DEFAULT="--no-default" ;;
    *) echo "모르는 옵션: $arg (--install / --install-deps / --no-default)"; exit 1 ;;
  esac
done

# --- AppImage 결과물 찾기 ---
# target 폴더는 환경마다 다릅니다. 아래 순서로 후보를 모아 찾습니다.
#   1) CARGO_TARGET_DIR 환경변수
#   2) ~/.cargo/config.toml(.cargo/config)의 [build] target-dir
#   3) ~/.cache/cargo-target
#   4) 프로젝트 .cargo/config.toml의 target-dir, src-tauri/target, target
# 그래도 없으면 build-appimage.log에 찍힌 "Finished 1 bundle at:" 경로를 씁니다.
TARGET_CANDIDATES=()

expand_home_path() {
  case "$1" in
    "~") printf '%s\n' "$HOME" ;;
    "~/"*) printf '%s/%s\n' "$HOME" "${1#~/}" ;;
    '$HOME') printf '%s\n' "$HOME" ;;
    '$HOME/'*) printf '%s/%s\n' "$HOME" "${1#\$HOME/}" ;;
    *) printf '%s\n' "$1" ;;
  esac
}

# $1: 경로, $2: 상대경로일 때 기준 폴더 (생략 시 현재 폴더)
add_target_candidate() {
  local dir
  [ -n "${1:-}" ] || return 0
  dir="$(expand_home_path "$1")"
  case "$dir" in
    /*) ;;
    *) dir="${2:-$(pwd)}/$dir" ;;
  esac
  local existing
  for existing in "${TARGET_CANDIDATES[@]:-}"; do
    [ "$existing" = "$dir" ] && return 0
  done
  TARGET_CANDIDATES+=("$dir")
}

# cargo config 파일에서 [build] target-dir 값만 뽑습니다.
config_target_dir() {
  [ -f "$1" ] || return 0
  awk '
    /^[[:space:]]*\[[^]]+\]/ {
      section = $0
      gsub(/[[:space:]\[\]]/, "", section)
      in_build = (section == "build")
      next
    }
    in_build && /^[[:space:]]*target-dir[[:space:]]*=/ {
      if (match($0, /"[^"]*"/) || match($0, /'\''[^'\'']*'\''/)) {
        print substr($0, RSTART + 1, RLENGTH - 2)
        exit
      }
    }
  ' "$1"
}

collect_target_candidates() {
  TARGET_CANDIDATES=()
  add_target_candidate "${CARGO_TARGET_DIR:-}"
  local cfg value
  for cfg in "$HOME/.cargo/config.toml" "$HOME/.cargo/config"; do
    value="$(config_target_dir "$cfg")"
    [ -n "$value" ] && add_target_candidate "$value" "$HOME"
  done
  add_target_candidate "$HOME/.cache/cargo-target"
  for cfg in ".cargo/config.toml" ".cargo/config" \
             "src-tauri/.cargo/config.toml" "src-tauri/.cargo/config"; do
    value="$(config_target_dir "$cfg")"
    if [ -n "$value" ]; then
      # config의 상대경로는 .cargo 폴더의 부모 폴더 기준입니다.
      add_target_candidate "$value" "$(cd "$(dirname "$cfg")/.." && pwd)"
    fi
  done
  add_target_candidate "src-tauri/target"
  add_target_candidate "target"
}

find_appimage() {
  collect_target_candidates
  local dir found
  for dir in "${TARGET_CANDIDATES[@]}"; do
    found="$(ls -t "$dir"/release/bundle/appimage/OMARealSearch_*.AppImage 2>/dev/null | head -1 || true)"
    if [ -n "$found" ] && [ -f "$found" ]; then
      printf '%s\n' "$found"
      return 0
    fi
  done
  # 빌드 로그에 완성 경로가 찍혀 있으면 그걸 씁니다.
  if [ -f build-appimage.log ]; then
    found="$(grep -oE '/[^[:space:]]+/OMARealSearch_[^/[:space:]]*\.AppImage' build-appimage.log | tail -1 || true)"
    if [ -n "$found" ] && [ -f "$found" ]; then
      printf '%s\n' "$found"
      return 0
    fi
  fi
  return 1
}

print_searched_places() {
  collect_target_candidates
  local dir
  for dir in "${TARGET_CANDIDATES[@]}"; do
    echo "  $dir/release/bundle/appimage/OMARealSearch_*.AppImage"
  done
}

# OMARealSearch AppImage인지 파일명으로 확인합니다.
# 공유 폴더의 OtherApp_*.AppImage 등 다른 앱을 결과물로 고르지 않기 위함입니다.
is_omarealsearch_appimage() {
  case "$(basename "$1")" in
    OMARealSearch.AppImage|OMARealSearch_*.AppImage) return 0 ;;
    *) return 1 ;;
  esac
}

# 1) 필요한 시스템 패키지 확인 (Tauri 2 + WebKitGTK + linuxdeploy)
#    Ubuntu(apt)와 Arch(pacman) 둘 다 지원합니다.
if command -v pacman >/dev/null 2>&1 && ! command -v apt >/dev/null 2>&1; then
  PKGS=(base-devel curl wget file patchelf desktop-file-utils squashfs-tools
        fuse2 xdg-utils webkit2gtk-4.1 gtk3 openssl libappindicator-gtk3 librsvg xdotool)
  MISSING=()
  for p in "${PKGS[@]}"; do
    pacman -Q "$p" >/dev/null 2>&1 || MISSING+=("$p")
  done
  if [ "${#MISSING[@]}" -gt 0 ]; then
    echo "빠진 패키지: ${MISSING[*]}"
    if [ "$INSTALL_DEPS" = 1 ]; then
      sudo pacman -S --needed "${MISSING[@]}"
    else
      echo "아래 명령으로 설치하거나, --install-deps 를 붙여 다시 실행하세요:"
      echo "  sudo pacman -S --needed ${MISSING[*]}"
      exit 1
    fi
  fi
else
  PKGS=(build-essential curl wget file patchelf desktop-file-utils squashfs-tools
        libfuse2t64 xdg-utils libwebkit2gtk-4.1-dev libgtk-3-dev
        libssl-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev)
  # 구버전 Ubuntu에는 libfuse2t64가 없고 libfuse2만 있습니다.
  if ! apt-cache show libfuse2t64 >/dev/null 2>&1; then
    PKGS=("${PKGS[@]/libfuse2t64/libfuse2}")
  fi
  MISSING=()
  for p in "${PKGS[@]}"; do
    dpkg -s "$p" >/dev/null 2>&1 || MISSING+=("$p")
  done
  if [ "${#MISSING[@]}" -gt 0 ]; then
    echo "빠진 패키지: ${MISSING[*]}"
    if [ "$INSTALL_DEPS" = 1 ]; then
      sudo apt update
      sudo apt install -y "${MISSING[@]}"
    else
      echo "아래 명령으로 설치하거나, --install-deps 를 붙여 다시 실행하세요:"
      echo "  sudo apt update && sudo apt install -y ${MISSING[*]}"
      exit 1
    fi
  fi
fi

# linuxdeploy가 실제로 쓰는 도구들이 있는지 미리 확인 (없으면 여기서 바로 알려줌)
for tool in file patchelf desktop-file-validate mksquashfs; do
  command -v "$tool" >/dev/null 2>&1 || \
    echo "주의: $tool 명령이 없습니다. --install-deps 를 붙여 다시 실행하세요."
done

# 2) Rust / tauri-cli 확인
command -v cargo >/dev/null || { echo "cargo가 없습니다. https://rustup.rs 에서 Rust를 먼저 설치하세요."; exit 1; }
if ! cargo tauri --version >/dev/null 2>&1; then
  echo "tauri-cli가 없어서 설치합니다 (처음 한 번만, 몇 분 걸립니다)..."
  cargo install tauri-cli --version "^2" --locked
fi

# 3) 빌드 전 정리
#    아이콘 권한이 0660이면 appimagetool이 "mode 0660, needs at least 0664"로
#    거부합니다. 아이콘 전체를 누구나 읽을 수 있게 하고, 이전 AppDir 캐시
#    (옛 desktop 파일이 남아 있을 수 있음)를 지워 새로 번들합니다.
find src-tauri/icons -type f -exec chmod a+r {} +
collect_target_candidates
for target_dir in "${TARGET_CANDIDATES[@]}"; do
  bundle_dir="$target_dir/release/bundle/appimage"
  case "$bundle_dir" in
    */release/bundle/appimage)
      # 공유 cargo target 폴더라 OtherApp 결과물은 건드리지 않고
      # OMARealSearch AppDir와 OMARealSearch_*.AppImage만 지웁니다.
      rm -rf "$bundle_dir/OMARealSearch.AppDir" "$bundle_dir"/OMARealSearch_*.AppImage
      ;;
  esac
done

# 4) 빌드
#    linuxdeploy/appimagetool 자체가 AppImage라 FUSE가 없으면 실행이 안 됩니다.
#    APPIMAGE_EXTRACT_AND_RUN=1 로 풀어서 실행하고, NO_STRIP=1 로 strip 단계에서
#    죽지 않게 합니다. --verbose 로 linuxdeploy 실제 에러가 로그에 남게 합니다.
echo "AppImage 빌드 중... (로그: build-appimage.log)"
export APPIMAGE_EXTRACT_AND_RUN=1
export NO_STRIP=1
set +e
cargo tauri build --bundles appimage --verbose 2>&1 | tee build-appimage.log
BUILD_RC=${PIPESTATUS[0]}
set -e
if [ "$BUILD_RC" -ne 0 ]; then
  echo
  echo "빌드 실패 (종료 코드 $BUILD_RC). 로그 마지막 60줄:"
  echo "------------------------------------------------------------"
  tail -n 60 build-appimage.log
  echo "------------------------------------------------------------"
  echo "전체 로그: $(pwd)/build-appimage.log"
  echo "linuxdeploy 단계에서 또 실패하면, 받아둔 linuxdeploy가 깨졌을 수 있습니다:"
  echo "  rm -rf ~/.cache/tauri"
  echo "  ./build-appimage.sh --install-deps --install"
  echo "그래도 안 되면 build-appimage.log 에서 linuxdeploy 에러 부분을 그대로 보내주세요."
  exit "$BUILD_RC"
fi

# 5) 결과물 찾기
#    CARGO_TARGET_DIR, ~/.cargo/config.toml의 target-dir,
#    ~/.cache/cargo-target 순으로 실제 target 폴더를 찾습니다.
APPIMAGE="$(find_appimage || true)"
if [ -z "$APPIMAGE" ]; then
  echo "빌드는 끝났는데 OMARealSearch AppImage 파일을 못 찾았습니다."
  echo "찾아본 곳:"
  print_searched_places
  echo "빌드 로그(build-appimage.log)의 'Finished 1 bundle at:' 아래 경로를 확인하세요."
  exit 1
fi
if ! is_omarealsearch_appimage "$APPIMAGE"; then
  echo "오류: OMARealSearch AppImage가 아닙니다: $APPIMAGE" >&2
  echo "OMARealSearch_*.AppImage 파일만 결과물로 쓸 수 있습니다. OtherApp 등 다른 앱은 고르지 않습니다." >&2
  exit 1
fi
chmod +x "$APPIMAGE"
case "$APPIMAGE" in
  /*) echo; echo "완성: $APPIMAGE" ;;
  *)  echo; echo "완성: $(pwd)/$APPIMAGE" ;;
esac

if [ "$INSTALL" = 1 ]; then
  ./install-appimage.sh "$APPIMAGE" $NO_DEFAULT
else
  echo "시스템에 설치하려면: ./install-appimage.sh"
fi
