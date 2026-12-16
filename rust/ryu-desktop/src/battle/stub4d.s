.syntax unified
.arm
.text
.equ TRIGGER, 0x023FD800
.equ MAILBOX, 0x023FD808
.equ GSYS_GLOBAL, 0x021410f4
.global stub_entry
stub_entry:
  stmdb sp!, {r0-r12, lr}
  ldr r4, =TRIGGER
  ldr r5, [r4]
  cmp r5, #1
  bne 9f
  mov r6, #2
  str r6, [r4]
  ldr r4, =GSYS_GLOBAL
  ldr r4, [r4]
  mov r0, r4
  mov r1, #0
  mov r2, #0
  mov r3, #1
  ldr r12, =0x02150c45
  blx r12
  ldr r5, =MAILBOX
  str r0, [r5]
  ldr r6, [r0, #0xc]
  str r6, [r5, #4]
  mov r7, #1
  str r7, [r6, #0x50]
  mov r7, #0
  str r7, [r6, #0x58]
  mov r7, #4
  str r7, [r0, #8]
  @ close the field first (child event), then the IRC event (parent) runs
  mov r0, r4
  ldr r12, =0x02016af1
  blx r12
  mov r1, r0
  mov r0, r4
  ldr r12, =0x020193a5
  blx r12
  ldr r5, =MAILBOX
  ldr r6, [r5]
  str r6, [r0]
  mov r2, r0
  mov r0, r4
  mov r1, r2
  ldr r12, =0x02016aed
  blx r12
9:
  ldmia sp!, {r0-r12, lr}
  ldr r12, =0x02180955
  bx r12
.ltorg
