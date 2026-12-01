/* pic32ck-boot: the bootloader in boot flash (BFM, 0x08000000), where the boot ROM loads the
 * stack pointer and PC from the first two words: cortex-m-rt's vector table goes there. The
 * Lower Boot region's 64 KiB of BFM (the Upper Boot region holds the boot state), less its last
 * 32 bytes: the table of routines the bootloader exports to the application (pic32c-boot's
 * `api`), at a fixed address. RAM all of it but the top 64 bytes, pic32c-boot's mailbox (the
 * application's startup zeroes the rest again). */
MEMORY
{
  FLASH    : ORIGIN = 0x08000000, LENGTH = 64K - 32
  BOOT_API : ORIGIN = 0x0800FFE0, LENGTH = 32
  RAM      : ORIGIN = 0x20000000, LENGTH = 512K - 64
}

SECTIONS
{
  .boot_api ORIGIN(BOOT_API) :
  {
    KEEP(*(.boot_api));
  } > BOOT_API
}
INSERT AFTER .rodata;

/* The exported routine runs inside the application, whose RAM this RAM is: the bootloader keeps
 * nothing in static memory. */
ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0 && SIZEOF(.uninit) == 0, "pic32ck-boot: no statics, or the exported routine would write the application's RAM");
