.syntax unified
.arm
.text
.equ LOCAL_NETID, 0x023FA800
.equ PEER_NETID,  0x023FA804
.equ RECV_CB,     0x023FA808
.equ OUT_SEQ,     0x023FA80C
.equ IN_SEQ,      0x023FA810
.equ IN_READ,     0x023FA814
.equ OUT_RING,    0x023FA840
.equ IN_RING,     0x023FB040

.global stub_true
stub_true:
    mov r0, #1
    bx lr
.global stub_false
stub_false:
    mov r0, #0
    bx lr
.global stub_three
stub_three:
    mov r0, #3
    bx lr
.global stub_void
stub_void:
    bx lr
.global stub_netid
stub_netid:
    ldr r0, =LOCAL_NETID
    ldr r0, [r0]
    bx lr
.global stub_setrecv
stub_setrecv:
    ldr r1, =RECV_CB
    str r0, [r1]
    mov r0, #1
    bx lr
.global stub_send
stub_send:
    stmdb sp!, {r4-r11, lr}
    mov r4, r0
    ldr r5, =OUT_SEQ
    ldr r6, [r5]
    and r7, r6, #15
    lsl r7, r7, #7
    ldr r8, =OUT_RING
    add r8, r8, r7
    mov r9, #25
1:
    ldr r10, [r4], #4
    str r10, [r8], #4
    subs r9, r9, #1
    bne 1b
    add r6, r6, #1
    str r6, [r5]
    mov r0, #1
    ldmia sp!, {r4-r11, lr}
    bx lr
.global stub_poll
stub_poll:
    stmdb sp!, {r4-r11, lr}
2:
    ldr r4, =IN_READ
    ldr r5, [r4]
    ldr r6, =IN_SEQ
    ldr r7, [r6]
    cmp r5, r7
    bhs 3f
    and r8, r5, #15
    lsl r8, r8, #7
    ldr r9, =IN_RING
    add r9, r9, r8
    add r5, r5, #1
    str r5, [r4]
    ldr r10, =RECV_CB
    ldr r10, [r10]
    cmp r10, #0
    beq 2b
    ldr r0, =PEER_NETID
    ldr r0, [r0]
    mov r1, r9
    mov r2, #100
    blx r10
    b 2b
3:
    ldmia sp!, {r4-r11, lr}
    bx lr
.ltorg
