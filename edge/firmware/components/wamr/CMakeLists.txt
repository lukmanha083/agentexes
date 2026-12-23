# WAMR as an ESP-IDF component, with the options the edge runtime needs.
#
# Not the component WAMR ships (build-scripts/esp-idf/wamr): that one sets its
# options from Kconfig and has none for the thread manager without the guest
# pthread library. The thread manager is what lets the host stop an instance
# that is in a loop (wasm_runtime_terminate); the pthread library would let a
# guest start threads, which no contract allows.

if (NOT CMAKE_BUILD_EARLY_EXPANSION)

  if (CONFIG_IDF_TARGET_ARCH_RISCV)
    if (CONFIG_IDF_TARGET_ESP32P4)
      set (WAMR_BUILD_TARGET "RISCV32_ILP32F")
    else ()
      set (WAMR_BUILD_TARGET "RISCV32_ILP32")
    endif ()
  elseif (CONFIG_IDF_TARGET_ARCH_XTENSA)
    set (WAMR_BUILD_TARGET "XTENSA")
  else ()
    message (FATAL_ERROR "Arch ${CONFIG_IDF_TARGET_ARCH} is not supported")
  endif ()

  set (WAMR_BUILD_PLATFORM "esp-idf")
  set (CMAKE_BUILD_TYPE Release)

  # Fast interpreter and AOT loader.
  set (WAMR_BUILD_INTERP 1)
  set (WAMR_BUILD_FAST_INTERP 1)
  set (WAMR_BUILD_AOT 1)
  # Compilers turn reference types on by default now (Rust since 1.87):
  # an indirect call then names its table in a form that a loader without
  # them refuses ("zero byte expected"), also in a module that uses none.
  set (WAMR_BUILD_REF_TYPES 1)
  # No WASI, libc or pthread for guests: the edge host API (contract C2)
  # replaces them, and each costs RAM.
  set (WAMR_BUILD_LIBC_BUILTIN 0)
  set (WAMR_BUILD_LIBC_WASI 0)
  set (WAMR_BUILD_LIB_PTHREAD 0)
  set (WAMR_BUILD_THREAD_MGR 1)
  # The call stack of a trap, for the exit event (C4 §4).
  set (WAMR_BUILD_DUMP_CALL_STACK 1)
  # Without this the thread manager cuts a guest's stack into five, one
  # part for the instance and four for threads that no contract lets a
  # guest start: a container with 8 KiB of stack would have 1.6.
  add_definitions (-DWASM_ENABLE_HEAP_AUX_STACK_ALLOCATION=1)

  set (WAMR_ROOT_DIR ${CMAKE_CURRENT_LIST_DIR}/../../../third_party/wasm-micro-runtime)
  include (${WAMR_ROOT_DIR}/build-scripts/runtime_lib.cmake)

  list (APPEND srcs "${WAMR_RUNTIME_LIB_SOURCE}"
                    "${PLATFORM_SHARED_SOURCE}")
  # WAMR's own allocator for ESP-IDF loses a block's content when the block
  # moves; edge_malloc.c says how.
  list (FILTER srcs EXCLUDE REGEX "espidf_malloc\\.c$")
  list (APPEND srcs "${CMAKE_CURRENT_LIST_DIR}/edge_malloc.c")

  set (include_dirs "${IWASM_DIR}/include"
                    "${UTILS_SHARED_DIR}"
                    "${PLATFORM_SHARED_DIR}"
                    "${PLATFORM_SHARED_DIR}/../include"
                    "${IWASM_COMMON_DIR}")
endif ()

idf_component_register(SRCS ${srcs}
                       INCLUDE_DIRS ${include_dirs}
                       REQUIRES pthread lwip esp_timer)

target_compile_options(${COMPONENT_LIB} PRIVATE "-Wno-format")

if (CONFIG_IDF_TARGET_ARCH_RISCV)
  if (CONFIG_IDF_TARGET_ESP32P4)
    target_compile_definitions(${COMPONENT_LIB} PUBLIC -DBUILD_TARGET_RISCV32_ILP32F=1)
  else ()
    target_compile_definitions(${COMPONENT_LIB} PUBLIC -DBUILD_TARGET_RISCV32_ILP32=1)
  endif ()
elseif (CONFIG_IDF_TARGET_ARCH_XTENSA)
  target_compile_definitions(${COMPONENT_LIB} PUBLIC -DBUILD_TARGET_XTENSA=1)
endif ()

target_compile_definitions(${COMPONENT_LIB} PUBLIC -DWASM_ENABLE_AOT=1 -DWASM_ENABLE_INTERP=1)
