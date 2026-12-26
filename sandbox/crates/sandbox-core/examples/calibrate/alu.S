        li t0, 0
1:      addi t0, t0, 1
        xor a0, a0, t0
        slli t1, t0, 3
        add a0, a0, t1
        j 1b
