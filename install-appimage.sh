#!/usr/bin/env bash
# OMARealSearch AppImage를 사용자 계정에 설치합니다 (sudo 불필요).
#   설치 위치 : ~/.local/opt/omarealsearch/OMARealSearch.AppImage
#   실행 명령 : omarealsearch  (~/.local/bin/omarealsearch 심볼릭 링크)
#   앱 메뉴   : ~/.local/share/applications/omarealsearch.desktop + 아이콘
# 사용법:
#   ./install-appimage.sh [AppImage 경로]   경로 생략 시 빌드 결과에서 최신 파일 사용
#   ./install-appimage.sh --no-default      압축 파일 기본 앱으로 등록하지 않음
#   ./install-appimage.sh --uninstall       설치한 것만 제거 (앱 데이터는 안 지움)
# v2: 이미지 파일 연결은 기본 앱을 바꾸지 않는 범위에서만
#   desktop 파일 MimeType을 형식별로 전부 넣고, xdg-mime default로
#   기본 앱까지 등록합니다. 제거하면 기본 앱 등록도 같이 지웁니다.
# v85: 경로를 생략하면 CARGO_TARGET_DIR 환경변수,
#   ~/.cargo/config.toml의 target-dir, ~/.cache/cargo-target 순으로
#   실제 target 폴더를 찾아 최신 AppImage를 설치합니다.
# v86: 앱 아이콘은 화면 상단 로고(SVG)를 그대로 렌더링한
#   src-tauri/icons/*.png를 크기별(32/128/256/512)로 복사하고,
#   desktop 파일 Icon=에 절대경로를 넣어 검정 아이콘이 안 나오게 합니다.
# v87: 공유 cargo target 폴더에 OtherApp_*.AppImage가 더 최신으로 같이
#   있어도 OMARealSearch_*.AppImage만 고릅니다. 인자로 다른 이름의 AppImage를
#   주면 오류로 거부하고 기존 설치를 그대로 둡니다. 빌드 로그 폴백도
#   OMARealSearch_ 패턴만 씁니다.
# v88: desktop 파일 StartupWMClass를 실제 Tauri identifier
#   (com.onemoreapp.omarealsearch)에 맞추고, 사용자 hicolor에
#   index.theme가 없으면 만들어 gtk-update-icon-cache가
#   "No theme index file"로 실패하지 않게 합니다. 설치·제거 후
#   update-desktop-database와 아이콘 캐시를 함께 갱신합니다.
set -euo pipefail
cd "$(dirname "$0")"

OPT_DIR="$HOME/.local/opt/omarealsearch"
BIN_LINK="$HOME/.local/bin/omarealsearch"
DESKTOP="$HOME/.local/share/applications/omarealsearch.desktop"
ICON_BASE="$HOME/.local/share/icons/hicolor"
ICON="$ICON_BASE/512x512/apps/omarealsearch.png"
ICON_SIZES="32 128 256 512"
# 파일 연결(더블클릭 열기) MIME 목록. tauri.conf.json fileAssociations와 맞춤.
MIME_TYPES=""  # 이미지 기본 앱을 멋대로 바꾸지 않는다
MIME_LIST_SEMICOLON="$(printf '%s' "$MIME_TYPES" | tr ' ' ';');"
SET_DEFAULT=1

# 사용자 hicolor 테마에 index.theme가 없으면 gtk-update-icon-cache가
# "No theme index file"로 실패합니다. 시스템 hicolor의 index.theme를
# 그대로 복사해 쓰고, 그것도 없으면 이 앱이 쓰는 크기만 담은
# 최소 index.theme를 만듭니다. 이미 있으면 건드리지 않습니다.
ensure_hicolor_index_theme() {
  mkdir -p "$ICON_BASE"
  [ -f "$ICON_BASE/index.theme" ] && return 0
  if [ -f /usr/share/icons/hicolor/index.theme ]; then
    install -m 644 /usr/share/icons/hicolor/index.theme "$ICON_BASE/index.theme"
    return 0
  fi
  cat > "$ICON_BASE/index.theme" <<'EOF'
[Icon Theme]
Name=Hicolor
Comment=Fallback icon theme
Hidden=true
Directories=32x32/apps,128x128/apps,256x256/apps,512x512/apps

[32x32/apps]
Size=32
Context=Applications
Type=Fixed

[128x128/apps]
Size=128
Context=Applications
Type=Fixed

[256x256/apps]
Size=256
Context=Applications
Type=Fixed

[512x512/apps]
Size=512
Context=Applications
Type=Fixed
EOF
  chmod 644 "$ICON_BASE/index.theme"
}

# desktop 파일과 아이콘 캐시를 앱 메뉴가 바로 읽을 수 있게 갱신합니다.
refresh_desktop_and_icon_cache() {
  ensure_hicolor_index_theme
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f "$ICON_BASE" 2>/dev/null || true
  fi
}

APPIMAGE_ARG=""
for arg in "$@"; do
  case "$arg" in
    --no-default) SET_DEFAULT=0 ;;
    --uninstall) APPIMAGE_ARG="--uninstall" ;;
    *) APPIMAGE_ARG="$arg" ;;
  esac
done

if [ "$APPIMAGE_ARG" = "--uninstall" ]; then
  # 기본 앱 등록(xdg-mime default)이 omarealsearch.desktop을 가리키면 지웁니다.
  for mimeapps in "$HOME/.config/mimeapps.list" "$HOME/.local/share/applications/mimeapps.list"; do
    if [ -f "$mimeapps" ]; then
      sed -i '/=omarealsearch\.desktop/d' "$mimeapps"
    fi
  done
  rm -rf "$OPT_DIR" "$BIN_LINK" "$DESKTOP"
  for size in $ICON_SIZES; do
    rm -f "$ICON_BASE/${size}x${size}/apps/omarealsearch.png"
  done
  refresh_desktop_and_icon_cache
  echo "제거했습니다. 설정(~/.config/omarealsearch)는 그대로 뒀습니다."
  exit 0
fi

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
# 공유 폴더의 OtherApp_*.AppImage 등 다른 앱을 OMARealSearch로 설치하지 않기 위함입니다.
is_omarealsearch_appimage() {
  case "$(basename "$1")" in
    OMARealSearch.AppImage|OMARealSearch_*.AppImage) return 0 ;;
    *) return 1 ;;
  esac
}

APPIMAGE="$APPIMAGE_ARG"
if [ -n "$APPIMAGE" ] && ! is_omarealsearch_appimage "$APPIMAGE"; then
  echo "오류: OMARealSearch AppImage가 아닙니다: $APPIMAGE" >&2
  echo "OMARealSearch_*.AppImage 파일만 설치할 수 있습니다. OtherApp 등 다른 앱은 설치하지 않습니다." >&2
  exit 1
fi
if [ -z "$APPIMAGE" ]; then
  APPIMAGE="$(find_appimage || true)"
fi
if [ -z "$APPIMAGE" ] || [ ! -f "$APPIMAGE" ]; then
  echo "OMARealSearch AppImage를 못 찾았습니다. 먼저 ./build-appimage.sh 로 빌드하세요."
  echo "찾아본 곳:"
  print_searched_places
  exit 1
fi
if ! is_omarealsearch_appimage "$APPIMAGE"; then
  echo "오류: OMARealSearch AppImage가 아닙니다: $APPIMAGE" >&2
  echo "OMARealSearch_*.AppImage 파일만 설치할 수 있습니다. OtherApp 등 다른 앱은 설치하지 않습니다." >&2
  exit 1
fi
echo "설치할 AppImage: $APPIMAGE"

mkdir -p "$OPT_DIR" "$HOME/.local/bin" "$(dirname "$DESKTOP")"
install -m 755 "$APPIMAGE" "$OPT_DIR/OMARealSearch.AppImage"
ln -sfn "$OPT_DIR/OMARealSearch.AppImage" "$BIN_LINK"
# OMARealSearch 전용 아이콘(보라 배경+주황 상자+지퍼+ZIP 배지)을 크기별로 복사합니다.
for size in $ICON_SIZES; do
  icon_dir="$ICON_BASE/${size}x${size}/apps"
  mkdir -p "$icon_dir"
  install -m 644 "src-tauri/icons/${size}x${size}.png" "$icon_dir/omarealsearch.png"
done

cat > "$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Name=OMARealSearch
Comment=압축하고 푸는 프로그램
TryExec=$OPT_DIR/OMARealSearch.AppImage
Exec="$OPT_DIR/OMARealSearch.AppImage" %F
Icon=$ICON
Terminal=false
Categories=Utility;Archiving;Compression;
MimeType=$MIME_LIST_SEMICOLON
StartupWMClass=com.onemoreapp.omarealsearch
EOF
chmod +x "$DESKTOP"
refresh_desktop_and_icon_cache

# 압축 파일 더블클릭 시 OMARealSearch으로 열리게 기본 앱 등록
if [ "$SET_DEFAULT" = 1 ]; then
  if command -v xdg-mime >/dev/null 2>&1; then
    for mime in $MIME_TYPES; do
      xdg-mime default omarealsearch.desktop "$mime" 2>/dev/null || true
    done
    echo "기본 파일관리자 설정은 바꾸지 않았습니다."
    echo "  설치 완료: omarealsearch 명령으로 실행"
    echo "  기본 앱을 바꾸려면 파일 오른쪽 클릭 > 다른 프로그램으로 열기에서 고르세요."
  else
    echo "주의: xdg-mime이 없어 기본 앱 등록을 못 했습니다 (Ubuntu: sudo apt install -y xdg-utils, Arch: sudo pacman -S xdg-utils)."
  fi
else
  echo "파일 연결: --no-default라 기본 앱은 바꾸지 않았습니다 (다른 프로그램으로 열기에는 OMARealSearch이 나옵니다)."
fi

echo "설치 완료: $OPT_DIR/OMARealSearch.AppImage"
echo "실행: 앱 메뉴에서 OMARealSearch 검색, 또는 터미널에서 omarealsearch"
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) echo "주의: ~/.local/bin 이 PATH에 없습니다. 앱 메뉴 실행은 그대로 됩니다." ;;
esac
echo "제거: ./install-appimage.sh --uninstall"
echo "실행이 안 되면 FUSE가 없는 경우입니다: Ubuntu는 sudo apt install -y libfuse2t64, Arch는 sudo pacman -S fuse2"
