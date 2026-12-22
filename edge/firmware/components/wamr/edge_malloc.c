/*
 * The allocator WAMR uses on the device, in place of the one in WAMR's
 * ESP-IDF platform (espidf_malloc.c, WAMR 2.4.6), which it is but for
 * os_realloc.
 *
 * A block is kept 8-byte aligned by 4 or 8 bytes before it, whichever its
 * address needs; the last 4 of them hold the address the heap gave, which
 * os_free reads. os_munmap of that platform frees with os_free what it
 * laid out the same way, so the layout stays.
 *
 * WAMR's os_realloc forgets that a block which moves may need the other
 * number of bytes before it: the content then sits 4 bytes away from
 * where the caller reads it. The loader grows its block stack that way
 * for a function with more than eight nested blocks, which then fails to
 * load, or loads and corrupts the heap. Here a block that grows is
 * copied into a new one.
 */

#include <stdlib.h>
#include <string.h>

#include "esp_heap_caps.h"
#include "platform_api_vmcore.h"
#include "platform_api_extension.h"

/* The address the heap gave for the block at `ptr`. */
static void *
origin_of(void *ptr)
{
    return (void *)*(uintptr_t *)((char *)ptr - sizeof(uintptr_t));
}

void *
os_malloc(unsigned size)
{
    char *origin = malloc(size + 8 + sizeof(uintptr_t));
    char *block;

    if (!origin) {
        return NULL;
    }
    block = origin + sizeof(uintptr_t);
    if ((uintptr_t)block & 7) {
        block = (char *)(((uintptr_t)block + 8) & ~(uintptr_t)7);
    }
    *(uintptr_t *)(block - sizeof(uintptr_t)) = (uintptr_t)origin;
    return block;
}

void *
os_realloc(void *ptr, unsigned size)
{
    void *grown = os_malloc(size);
    char *origin;
    size_t had;

    /* As realloc: the old block stays when there is no new one. */
    if (!ptr || !grown) {
        return grown;
    }
    origin = origin_of(ptr);
    had = heap_caps_get_allocated_size(origin) - ((char *)ptr - origin);
    memcpy(grown, ptr, had < size ? had : size);
    free(origin);
    return grown;
}

void
os_free(void *ptr)
{
    if (ptr) {
        free(origin_of(ptr));
    }
}

int
os_dumps_proc_mem_info(char *out, unsigned int size)
{
    return -1;
}
