#!/usr/bin/env bash
# Regenerates all bitmap fonts in dps-ui/src/fonts (run from the repository root).
set -euo pipefail
M=tools/mkfont.py
NOTO=/usr/share/fonts/noto
F=fonts
O=dps-ui/src/fonts
NUM="0123456789.-+ "
# classic screens (Noto Sans Mono)
python3 $M $NOTO/NotoSansMono-Regular.ttf 16 SMALL $O/small.rs --mono --swap
python3 $M $NOTO/NotoSansMono-Bold.ttf 28 LARGE $O/large.rs --mono --chars "${NUM}VA-"
# neon themes (Chakra Petch)
python3 $M $F/ChakraPetch-Bold.ttf 40 NEON_BIG $O/neon_big.rs --tabular --chars "$NUM"
python3 $M $F/ChakraPetch-SemiBold.ttf 18 NEON_MED $O/neon_med.rs --tabular --swap
python3 $M $F/ChakraPetch-SemiBold.ttf 12 NEON_SMALL $O/neon_small.rs --tabular --swap
# LCARS-style theme (Antonio, variable weight)
python3 $M "$F/Antonio[wght].ttf" 36 LCARS_BIG $O/lcars_big.rs --tabular --weight 700 --chars "$NUM"
python3 $M "$F/Antonio[wght].ttf" 20 LCARS_MED $O/lcars_med.rs --tabular --weight 600 --swap
python3 $M "$F/Antonio[wght].ttf" 12 LCARS_SMALL $O/lcars_small.rs --tabular --weight 600 --swap
# settings menu and classic screen (Noto Sans, after the stock menu look)
python3 $M $NOTO/NotoSans-Medium.ttf 15 MENU $O/menu.rs --tabular --swap --extra "°"
python3 $M $NOTO/NotoSans-SemiBold.ttf 15 MENU_BOLD $O/menu_bold.rs --tabular --swap --extra "°"
