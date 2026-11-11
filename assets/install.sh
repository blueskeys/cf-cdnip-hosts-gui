#!/bin/sh
# cf-hosts-gui 用户级安装(免 sudo):二进制 → ~/.local/bin,desktop + 图标 → ~/.local/share。
# 前置:~/.local/bin 需在 PATH 中(默认 .profile 已含)。
# 卸载:删除 ~/.local/bin/cf-hosts-gui、~/.local/share/cf-hosts-gui、
#       ~/.local/share/applications/cf-hosts-gui.desktop
#       与 ~/.local/share/icons/hicolor/*/apps/cf-hosts-gui.png。
set -e

if [ -n "$1" ]; then
  SRC="$1"   # 从指定目录取资源(默认脚本所在目录)
else
  SRC="$(cd "$(dirname "$0")" && pwd)"
fi

BIN_DIR="$HOME/.local/bin"
DESKTOP_DIR="$HOME/.local/share/applications"

mkdir -p "$BIN_DIR" "$DESKTOP_DIR"
install -m 755 "$SRC/cf-hosts-gui" "$BIN_DIR/cf-hosts-gui"

# cfst 与 IP 段文件(x64 包附带):装到 ~/.local/share/cf-hosts-gui/bin,
# 程序按 <exe>/../share/cf-hosts-gui/bin 布局自动探测
if [ -f "$SRC/bin/cfst" ]; then
  SHARE_BIN="$HOME/.local/share/cf-hosts-gui/bin"
  mkdir -p "$SHARE_BIN"
  install -m 755 "$SRC/bin/cfst" "$SHARE_BIN/cfst"
  [ -f "$SRC/bin/ip.txt" ] && install -m 644 "$SRC/bin/ip.txt" "$SHARE_BIN/ip.txt"
fi

if [ -f "$SRC/cf-hosts-gui.desktop" ]; then
  install -m 644 "$SRC/cf-hosts-gui.desktop" "$DESKTOP_DIR/cf-hosts-gui.desktop"
fi

# hicolor 图标:按尺寸落到对应目录,缺失尺寸由桌面环境自动缩放
for png in "$SRC"/cf-hosts-gui-*.png; do
  [ -f "$png" ] || continue
  size=$(basename "$png" | sed 's/.*-\([0-9]*\)\.png/\1/')
  mkdir -p "$HOME/.local/share/icons/hicolor/${size}x${size}/apps"
  install -m 644 "$png" "$HOME/.local/share/icons/hicolor/${size}x${size}/apps/cf-hosts-gui.png"
done

# 刷新缓存(命令不存在也不报错)
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DESKTOP_DIR" || true

echo "已安装:"
echo "  $BIN_DIR/cf-hosts-gui"
echo "  $DESKTOP_DIR/cf-hosts-gui.desktop"
echo "如应用菜单未立刻出现,重新登录或运行: touch ~/.local/share/applications/cf-hosts-gui.desktop"
