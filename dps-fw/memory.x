/*
 * AT32F415xC: 256 KB flash, 32 KB RAM.
 *   0x08000000-0x080077FF  stock MSC bootloader (never touched)
 *   0x08007800-0x0803EFFF  this firmware
 *   0x0803F000-0x0803F7FF  reserved for our own settings (later)
 *   0x0803F800-0x0803FFFF  stock settings/calibration page; the byte at 0x0803FC00
 *                          is the bootloader's "start app" flag and must stay 0x00
 */
MEMORY
{
  FLASH : ORIGIN = 0x08007800, LENGTH = 0x0803F000 - 0x08007800
  RAM   : ORIGIN = 0x20000000, LENGTH = 32K
}

/* below 0x20008000 so bootloader-style SP checks ((SP & 0x2FFF8000) == 0x20000000) pass */
_stack_start = 0x20007FF0;
