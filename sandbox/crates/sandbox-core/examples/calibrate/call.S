        li t0, 0
1:      addi t0, t0, 1
        jal ra, 2f
        bnez t0, 1b
2:      add a0, a0, t0
        ret
