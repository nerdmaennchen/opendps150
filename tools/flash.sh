#!/usr/bin/env bash
# Flash an app image (.bin, linked for 0x08007800) via SWD (Pico probe / CMSIS-DAP) with OpenOCD.
# Only erases the 2 KB sectors the image covers; bootloader (0x08000000-0x080077FF) and the
# settings/flag sector (0x0803F800-0x0803FFFF) are never touched.
# probe-rs cannot reset+halt this chip without an nRST line, so flashing goes through OpenOCD;
# for logs use: probe-rs attach --chip AT32F415CCT7 <elf>
set -euo pipefail

BIN=${1:?usage: flash.sh <image.bin>}
APP=0x08007800
LIMIT=0x0803F000
SIZE=$(stat -c %s "$BIN")
END=$((APP + SIZE))
if (( END > LIMIT )); then echo "image too large ($SIZE bytes)"; exit 1; fi
python3 "$(dirname "$0")/check_image.py" "$BIN"

# the probe can only serve one client: a running `probe-rs attach` makes OpenOCD fail mid-way
if pgrep -x probe-rs >/dev/null || pgrep -x openocd >/dev/null; then
    echo "probe busy (probe-rs/openocd running) - stop it first"; exit 1
fi

# sector list (2 KB each) covering the image
SECTORS=""
for ((a = APP; a < END; a += 0x800)); do SECTORS+=" $(printf 0x%08x $a)"; done

CFG=$(mktemp --suffix=.cfg)
trap 'rm -f "$CFG"' EXIT
cat > "$CFG" <<EOF
adapter driver cmsis-dap
transport select swd
adapter speed 4000
swd newdap chip cpu -enable
dap create chip.dap -chain-position chip.cpu
target create chip.cpu cortex_m -dap chip.dap
cortex_m reset_config sysresetreq
init
halt
# the timers keep running while the core is halted: switch the output off like stock
# (VSET -> 0, gate clock TMR2 CH2 -> 0, PB11/PB12 low) before touching the flash
write_memory 0x40014C34 32 {0}
write_memory 0x40000038 32 {0}
write_memory 0x40010C14 32 {0x1800}
echo "output stage forced off"
proc rd {a} { return [lindex [read_memory \$a 32 1] 0] }
proc wait_idle {what} {
    for {set i 0} {\$i < 2000} {incr i} {
        set s [rd 0x4002200C]
        if {(\$s & 1) == 0} {
            if {\$s & 0x14} { echo [format "ERROR %s: STS=0x%08x" \$what \$s]; shutdown error }
            return
        }
        sleep 2
    }
    echo "ERROR \$what: Timeout"; shutdown error
}
if {[rd 0x4002201C] & 2} { echo "ERROR: flash access protection (FAP) is active"; shutdown error }
write_memory 0x40022004 32 {0x45670123}
write_memory 0x40022004 32 {0xCDEF89AB}
write_memory 0x4002200C 32 {0x34}
foreach s {$SECTORS} {
    write_memory 0x40022010 32 {0x02}
    write_memory 0x40022014 32 \$s
    write_memory 0x40022010 32 {0x42}
    wait_idle "Erase \$s"
}
write_memory 0x40022010 32 {0x01}
load_image $BIN $APP bin
wait_idle "program"
write_memory 0x40022010 32 {0x80}
verify_image $BIN $APP bin
reset run
shutdown
EOF
openocd -f "$CFG" 2>&1 | grep -vE "^(Info|Open On|Licensed|For bug|\s+http|Warn : not enough working|Error: No working memory)" || true
echo "flash.sh: $BIN -> $APP ($SIZE bytes, $(echo $SECTORS | wc -w) sectors)"
