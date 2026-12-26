        li t2, 0x100000
        li t0, 0
1:      andi t1, t0, 1023
        slli t1, t1, 3
        add t1, t1, t2
        ld t3, 0(t1)
        add a0, a0, t3
        addi t0, t0, 1
        j 1b
