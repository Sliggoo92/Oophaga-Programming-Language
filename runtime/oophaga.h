/* Oophaga runtime, copied into every generated program. Needs GCC or Clang.
   Define OO_PROFILE_MANAGED, OO_PROFILE_EMBEDDED or OO_PROFILE_BARE. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#if defined(_WIN32) && defined(OO_USE_NET)
#include <winsock2.h>
#include <ws2tcpip.h>
#define OO_HAVE_WINDOWS
#endif
#ifndef OO_PROFILE_BARE
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#endif

#define OO_FN static __attribute__((unused))
#ifdef OO_USE_THREADS
#define OO_TLS __thread
#else
#define OO_TLS
#endif
#define OO_STRING2(x) #x
#define OO_STRING(x) OO_STRING2(x)
#define OO_SYMBOL(name) OO_STRING(__USER_LABEL_PREFIX__) name

/* ---- output and failure ---- */
#ifdef OO_PROFILE_BARE
/* You provide these two. */
extern void oo_putc(char c);
extern void oo_halt(int code) __attribute__((noreturn));
__attribute__((weak)) void *memcpy(void *d, const void *s, size_t n) {
    volatile unsigned char *a = d; const unsigned char *b = s;
    while (n--) *a++ = *b++;
    return d;
}
__attribute__((weak)) void *memmove(void *d, const void *s, size_t n) {
    volatile unsigned char *a = d; const unsigned char *b = s;
    if ((uintptr_t)a < (uintptr_t)b) while (n--) *a++ = *b++;
    else while (n--) a[n] = b[n];
    return d;
}
__attribute__((weak)) void *memset(void *d, int c, size_t n) {
    volatile unsigned char *a = d;
    while (n--) *a++ = (unsigned char)c;
    return d;
}
OO_FN void oo_err(const char *s) { while (*s) oo_putc(*s++); }
#else
OO_FN void oo_putc(char c) { putchar((unsigned char)c); }
OO_FN void oo_err(const char *s) { fputs(s, stderr); }
static __attribute__((noreturn)) void oo_halt(int code) { exit(code); }
#endif

OO_FN void oo_write(const char *s) { while (*s) oo_putc(*s++); }

static OO_TLS char *oo_stack_base;
static __attribute__((noreturn, cold, unused)) void oo_fail(const char *what, int at) {
    char num[12];
    int i = 11, line = at % 1000000;
    num[11] = 0;
    do { num[--i] = (char)('0' + line % 10); line /= 10; } while (line);
#ifndef OO_PROFILE_BARE
    fflush(stdout);
#endif
    oo_err("runtime error");
    if (line) {
        oo_err(" (");
        oo_err(oo_files[at / 1000000]);
        oo_err(":");
        oo_err(num + i);
        oo_err(")");
    }
    oo_err(": ");
    oo_err(what);
    oo_err("\n");
    oo_halt(101);
}
OO_FN void oo_need(bool ok, const char *what, int at) { if (!ok) oo_fail(what, at); }
OO_FN void oo_assert(bool ok, int at) { if (!ok) oo_fail("assertion failed", at); }
OO_FN void *oo_nn(const void *p, int at) {
    if (!p) oo_fail("used a null reference", at);
    return (void *)p;
}

/* Stops runaway recursion with a message instead of a crash. */
#if !defined(OO_STACK_MAX) && !defined(OO_PROFILE_BARE)
#ifdef _WIN32
#define OO_STACK_MAX (768u * 1024)
#else
#define OO_STACK_MAX (6u * 1024 * 1024)
#endif
#endif
OO_FN inline void oo_stack_check(void) {
#ifdef OO_STACK_MAX
    char here;
    if ((uintptr_t)oo_stack_base - (uintptr_t)&here > OO_STACK_MAX) oo_fail("stack overflow (recursion too deep)", 0);
#endif
}

/* ---- memory ---- */
typedef struct { int32_t id; bool gone; } oo_obj;

#ifdef OO_PROFILE_MANAGED
/* A small conservative mark-and-sweep collector. */
OO_FN void oo_forget_texts(void);
#ifndef OO_GC_MIN
#define OO_GC_MIN (1u << 20)
#endif
typedef struct { char *p; size_t n; bool mark; } oo_block;
static OO_TLS oo_block *oo_blocks;
static OO_TLS size_t oo_count, oo_cap, oo_since, oo_live, *oo_todo, oo_ntodo;
static OO_TLS struct { const void *p; size_t n; } *oo_roots;
static OO_TLS size_t oo_nroots, oo_croots;

OO_FN void oo_root(const void *p, size_t n) {
    if (oo_nroots == oo_croots) {
        oo_croots = oo_croots * 2 + 16;
        oo_roots = realloc(oo_roots, oo_croots * sizeof *oo_roots);
        if (!oo_roots) oo_fail("out of memory", 0);
    }
    oo_roots[oo_nroots].p = p;
    oo_roots[oo_nroots++].n = n;
}
OO_FN int oo_by_address(const void *a, const void *b) {
    uintptr_t x = (uintptr_t)((const oo_block *)a)->p, y = (uintptr_t)((const oo_block *)b)->p;
    return (x > y) - (x < y);
}
OO_FN void oo_mark(uintptr_t v) {
    size_t lo = 0, hi = oo_count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if ((uintptr_t)oo_blocks[mid].p <= v) lo = mid + 1; else hi = mid;
    }
    if (!lo) return;
    oo_block *b = &oo_blocks[lo - 1];
    if (v - (uintptr_t)b->p < b->n && !b->mark) {
        b->mark = true;
        oo_todo[oo_ntodo++] = lo - 1;
    }
}
static __attribute__((noinline, unused, no_sanitize_address)) void oo_scan(const char *lo, const char *hi) {
    lo = (const char *)(((uintptr_t)lo + sizeof(void *) - 1) & ~(uintptr_t)(sizeof(void *) - 1));
    for (; lo + sizeof(void *) <= hi; lo += sizeof(void *)) oo_mark(*(const uintptr_t *)lo);
}
static __attribute__((noinline, unused)) void oo_scan_stack(void) {
    volatile char here = 0;
    oo_scan((const char *)&here, oo_stack_base);
}
static __attribute__((noinline, unused)) void oo_collect(void) {
    __builtin_unwind_init(); /* spill registers so the scan sees them */
    qsort(oo_blocks, oo_count, sizeof *oo_blocks, oo_by_address);
    oo_todo = malloc((oo_count + 1) * sizeof *oo_todo);
    if (!oo_todo) oo_fail("out of memory", 0);
    oo_ntodo = 0;
    oo_scan_stack();
    for (size_t i = 0; i < oo_nroots; i++)
        oo_scan(oo_roots[i].p, (const char *)oo_roots[i].p + oo_roots[i].n);
    while (oo_ntodo) {
        oo_block b = oo_blocks[oo_todo[--oo_ntodo]];
        oo_scan(b.p, b.p + b.n);
    }
    size_t kept = 0;
    oo_live = 0;
    for (size_t i = 0; i < oo_count; i++) {
        if (oo_blocks[i].mark) {
            oo_blocks[i].mark = false;
            oo_live += oo_blocks[i].n;
            oo_blocks[kept++] = oo_blocks[i];
        } else {
            free(oo_blocks[i].p);
        }
    }
    oo_count = kept;
    oo_forget_texts(); /* freed memory may be reused */
    oo_since = 0;
    free(oo_todo);
}
OO_FN void *oo_alloc(size_t n) {
    if (!n) n = 1;
    if (oo_since >= OO_GC_MIN && oo_since >= oo_live) oo_collect();
    if (oo_count == oo_cap) {
        oo_cap = oo_cap * 2 + 64;
        oo_blocks = realloc(oo_blocks, oo_cap * sizeof *oo_blocks);
        if (!oo_blocks) oo_fail("out of memory", 0);
    }
    char *p = calloc(1, n);
    if (!p) { oo_collect(); p = calloc(1, n); }
    if (!p) oo_fail("out of memory", 0);
    oo_blocks[oo_count].p = p;
    oo_blocks[oo_count].n = n;
    oo_blocks[oo_count++].mark = false;
    oo_since += n;
    return p;
}
#else
/* Embedded and bare-metal: a fixed pool that is never reclaimed. */
#ifndef OO_HEAP_SIZE
#define OO_HEAP_SIZE 65536
#endif
static _Alignas(16) unsigned char oo_heap[OO_HEAP_SIZE];
static size_t oo_used;
OO_FN void *oo_alloc(size_t n) {
    if (n > OO_HEAP_SIZE) oo_fail("out of memory", 0);
    n = (n + 15) & ~(size_t)15;
    if (!n) n = 16;
    if (n > OO_HEAP_SIZE - oo_used) oo_fail("out of memory", 0);
    void *p = oo_heap + oo_used;
    oo_used += n;
    return p;
}
#endif
OO_FN void *oo_new_obj(size_t n, int id) {
    oo_obj *o = oo_alloc(n);
    o->id = id;
    return o;
}

/* ---- checked arithmetic ---- */
#define OO_COMMON(S, T)                                                        \
    OO_FN T oo_add_##S(T a, T b, int at) {                                     \
        T r;                                                                   \
        if (__builtin_add_overflow(a, b, &r)) oo_fail("integer overflow", at); \
        return r;                                                              \
    }                                                                          \
    OO_FN T oo_sub_##S(T a, T b, int at) {                                     \
        T r;                                                                   \
        if (__builtin_sub_overflow(a, b, &r)) oo_fail("integer overflow", at); \
        return r;                                                              \
    }                                                                          \
    OO_FN T oo_mul_##S(T a, T b, int at) {                                     \
        T r;                                                                   \
        if (__builtin_mul_overflow(a, b, &r)) oo_fail("integer overflow", at); \
        return r;                                                              \
    }                                                                          \
    OO_FN T oo_ipow_##S(T base, uint64_t exp, int at) {                        \
        T r = 1;                                                               \
        while (exp) {                                                          \
            if (exp & 1) r = oo_mul_##S(r, base, at);                          \
            exp >>= 1;                                                         \
            if (exp) base = oo_mul_##S(base, base, at);                        \
        }                                                                      \
        return r;                                                              \
    }

#define OO_SIGNED(S, T, MIN, MAX)                                              \
    OO_COMMON(S, T)                                                            \
    OO_FN T oo_div_##S(T a, T b, int at) {                                     \
        if (b == 0) oo_fail("division by zero", at);                           \
        if (a == MIN && b == -1) oo_fail("integer overflow", at);              \
        return (T)(a / b);                                                     \
    }                                                                          \
    OO_FN T oo_rem_##S(T a, T b, int at) {                                     \
        if (b == 0) oo_fail("division by zero", at);                           \
        if (b == -1) return 0;                                                 \
        return (T)(a % b);                                                     \
    }                                                                          \
    OO_FN T oo_pow_##S(T a, T b, int at) {                                     \
        if (b < 0) oo_fail("negative integer exponent", at);                   \
        return oo_ipow_##S(a, (uint64_t)b, at);                                \
    }                                                                          \
    OO_FN T oo_i_to_##S(int64_t v, int at) {                                   \
        if (v < MIN || v > MAX) oo_fail("conversion out of range", at);        \
        return (T)v;                                                           \
    }                                                                          \
    OO_FN T oo_u_to_##S(uint64_t v, int at) {                                  \
        if (v > (uint64_t)MAX) oo_fail("conversion out of range", at);         \
        return (T)v;                                                           \
    }

#define OO_UNSIGNED(S, T, MAX)                                                 \
    OO_COMMON(S, T)                                                            \
    OO_FN T oo_div_##S(T a, T b, int at) {                                     \
        if (b == 0) oo_fail("division by zero", at);                           \
        return (T)(a / b);                                                     \
    }                                                                          \
    OO_FN T oo_rem_##S(T a, T b, int at) {                                     \
        if (b == 0) oo_fail("division by zero", at);                           \
        return (T)(a % b);                                                     \
    }                                                                          \
    OO_FN T oo_pow_##S(T a, T b, int at) { return oo_ipow_##S(a, b, at); }     \
    OO_FN T oo_i_to_##S(int64_t v, int at) {                                   \
        if (v < 0 || (uint64_t)v > MAX) oo_fail("conversion out of range", at); \
        return (T)v;                                                           \
    }                                                                          \
    OO_FN T oo_u_to_##S(uint64_t v, int at) {                                  \
        if (v > MAX) oo_fail("conversion out of range", at);                   \
        return (T)v;                                                           \
    }

OO_SIGNED(i8, int8_t, INT8_MIN, INT8_MAX)
OO_SIGNED(i16, int16_t, INT16_MIN, INT16_MAX)
OO_SIGNED(i32, int32_t, INT32_MIN, INT32_MAX)
OO_SIGNED(i64, int64_t, INT64_MIN, INT64_MAX)
OO_UNSIGNED(u8, uint8_t, UINT8_MAX)
OO_UNSIGNED(u16, uint16_t, UINT16_MAX)
OO_UNSIGNED(u32, uint32_t, UINT32_MAX)
OO_UNSIGNED(u64, uint64_t, UINT64_MAX)

#define OO_F_TO(S, T, LOW, HIGH)                                               \
    OO_FN T oo_f_to_##S(double v, int at) {                                    \
        double t = __builtin_trunc(v);                                         \
        if (!(t >= (LOW) && t < (HIGH))) oo_fail("conversion out of range", at); \
        return (T)t;                                                           \
    }
OO_F_TO(i8, int8_t, -128.0, 128.0)
OO_F_TO(i16, int16_t, -32768.0, 32768.0)
OO_F_TO(i32, int32_t, -2147483648.0, 2147483648.0)
OO_F_TO(i64, int64_t, -9223372036854775808.0, 9223372036854775808.0)
OO_F_TO(u8, uint8_t, 0.0, 256.0)
OO_F_TO(u16, uint16_t, 0.0, 65536.0)
OO_F_TO(u32, uint32_t, 0.0, 4294967296.0)
OO_F_TO(u64, uint64_t, 0.0, 18446744073709551616.0)

OO_FN float oo_f64_to_f32(double v, int at) {
    float r = (float)v;
    if (__builtin_isinf(r) && !__builtin_isinf(v)) oo_fail("conversion out of range", at);
    return r;
}
OO_FN uint32_t oo_u_to_char(uint64_t v, int at) {
    if (v == 0 || v > 0x10FFFF || (v >= 0xD800 && v <= 0xDFFF)) oo_fail("conversion out of range", at);
    return (uint32_t)v;
}
OO_FN uint32_t oo_i_to_char(int64_t v, int at) {
    if (v < 0) oo_fail("conversion out of range", at);
    return oo_u_to_char((uint64_t)v, at);
}

/* ---- decimal: a 64-bit count of millionths ---- */
OO_FN int64_t oo_add_dec(int64_t a, int64_t b, int at) { return oo_add_i64(a, b, at); }
OO_FN int64_t oo_sub_dec(int64_t a, int64_t b, int at) { return oo_sub_i64(a, b, at); }
OO_FN int64_t oo_rem_dec(int64_t a, int64_t b, int at) { return oo_rem_i64(a, b, at); }
/* a * b / d with a 128-bit middle step, rounding half away from zero. */
OO_FN int64_t oo_muldiv(int64_t a, int64_t b, int64_t d, int at) {
    if (d == 0) oo_fail("division by zero", at);
    bool neg = (a < 0) ^ (b < 0) ^ (d < 0);
    uint64_t x = a < 0 ? 0 - (uint64_t)a : (uint64_t)a;
    uint64_t y = b < 0 ? 0 - (uint64_t)b : (uint64_t)b;
    uint64_t z = d < 0 ? 0 - (uint64_t)d : (uint64_t)d;
    uint64_t m = 0xffffffffu;
    uint64_t p0 = (x & m) * (y & m), p1 = (x & m) * (y >> 32), p2 = (x >> 32) * (y & m), p3 = (x >> 32) * (y >> 32);
    uint64_t mid = (p0 >> 32) + (p1 & m) + (p2 & m);
    uint64_t lo = (mid << 32) | (p0 & m), r = p3 + (p1 >> 32) + (p2 >> 32) + (mid >> 32), q = 0;
    if (r >= z) oo_fail("decimal overflow", at);
    for (int i = 63; i >= 0; i--) {
        bool carry = r >> 63;
        r = (r << 1) | ((lo >> i) & 1);
        if (carry || r >= z) { r -= z; q |= (uint64_t)1 << i; }
    }
    if (r >= z - r) { if (q == UINT64_MAX) oo_fail("decimal overflow", at); q++; }
    if (q > (uint64_t)INT64_MAX + neg) oo_fail("decimal overflow", at);
    return neg ? (int64_t)(0 - q) : (int64_t)q;
}
OO_FN int64_t oo_mul_dec(int64_t a, int64_t b, int at) { return oo_muldiv(a, b, 1000000, at); }
OO_FN int64_t oo_div_dec(int64_t a, int64_t b, int at) { return oo_muldiv(a, 1000000, b, at); }
OO_FN int64_t oo_i_to_dec(int64_t v, int at) { return oo_mul_i64(v, 1000000, at); }
OO_FN int64_t oo_u_to_dec(uint64_t v, int at) { return oo_mul_i64(oo_u_to_i64(v, at), 1000000, at); }
OO_FN int64_t oo_f_to_dec(double v, int at) {
    double t = v * 1000000.0;
    return oo_f_to_i64(t + (t < 0 ? -0.5 : 0.5), at);
}

/* ---- strings ---- */
OO_FN int oo_strcmp(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return (unsigned char)*a - (unsigned char)*b;
}
/* Positions count code points, but text is stored as bytes. A small cache keeps
   what is known about recently used strings, so that `s[i]` and `.length` do not
   rescan from the start each time. Strings never change, so entries stay true
   until the memory is reused, and the collector clears the cache then. */
#define OO_TEXTS 8
#define OO_STRIDE 64
typedef struct {
    const char *s;
    int64_t count;          /* characters */
    bool ascii;             /* one byte each: position equals offset */
    size_t *marks;          /* offset of every 64th character */
    int64_t at;             /* last position looked up */
    size_t offset;
} oo_text;
static OO_TLS oo_text oo_texts[OO_TEXTS];
static OO_TLS unsigned oo_next_text;

OO_FN void oo_forget_texts(void) {
    for (int i = 0; i < OO_TEXTS; i++) {
#ifndef OO_PROFILE_BARE
        free(oo_texts[i].marks);
#endif
        oo_texts[i].marks = 0;
        oo_texts[i].s = 0;
    }
}
OO_FN oo_text *oo_info(const char *s) {
    for (int i = 0; i < OO_TEXTS; i++)
        if (oo_texts[i].s == s) return &oo_texts[i];
    oo_text *t = &oo_texts[oo_next_text++ % OO_TEXTS];
#ifndef OO_PROFILE_BARE
    free(t->marks);
#endif
    t->marks = 0;
    t->s = s;
    t->at = 0;
    t->offset = 0;
    int64_t count = 0;
    size_t n = 0;
    for (; s[n]; n++) count += ((unsigned char)s[n] & 0xC0) != 0x80;
    t->count = count;
    t->ascii = (size_t)count == n;
#ifndef OO_PROFILE_BARE
    if (!t->ascii && count > OO_STRIDE) {
        t->marks = malloc((size_t)(count / OO_STRIDE + 1) * sizeof *t->marks);
        if (t->marks) {
            int64_t c = 0;
            for (size_t i = 0; i < n; i++)
                if (((unsigned char)s[i] & 0xC0) != 0x80) {
                    if (c % OO_STRIDE == 0) t->marks[c / OO_STRIDE] = i;
                    c++;
                }
        }
    }
#endif
    return t;
}
/* Byte offset of character `i`, where 0 <= i <= count. */
OO_FN const char *oo_position(const char *s, oo_text *t, int64_t i) {
    if (t->ascii) return s + i;
    if (i < t->at || i - t->at > OO_STRIDE) {
        if (t->marks && i < t->count) {
            t->at = i - i % OO_STRIDE;
            t->offset = t->marks[i / OO_STRIDE];
        } else if (i < t->at) {
            t->at = 0;
            t->offset = 0;
        }
    }
    const char *p = s + t->offset;
    while (t->at < i && *p) {
        p++;
        while (((unsigned char)*p & 0xC0) == 0x80) p++;
        t->at++;
    }
    t->offset = (size_t)(p - s);
    return p;
}
OO_FN int32_t oo_strlen(const char *s) { return (int32_t)oo_info(s)->count; }

/* ---- arrays ---- */
typedef struct { int64_t len, cap; uint32_t esize; bool fixed; unsigned char *data; } oo_array;

OO_FN oo_array *oo_array_new(size_t esize, int64_t n, bool fixed) {
    oo_array *a = oo_alloc(sizeof *a);
    a->esize = (uint32_t)esize;
    a->fixed = fixed;
    if (n) {
        if ((uint64_t)n > SIZE_MAX / esize) oo_fail("out of memory", 0);
        a->data = oo_alloc((size_t)n * esize);
        a->len = a->cap = n;
    }
    return a;
}
OO_FN int32_t oo_len(const oo_array *a, int at) {
    oo_nn(a, at);
    return (int32_t)a->len;
}
OO_FN void *oo_array_at(const oo_array *a, int64_t i, int at) {
    oo_nn(a, at);
    if (i < 0 || i >= a->len) oo_fail("index out of range", at);
    return a->data + (size_t)i * a->esize;
}
OO_FN void *oo_array_push(oo_array *a, int at) {
    oo_nn(a, at);
    if (a->fixed) oo_fail("a fixed-size array cannot change length", at);
    if (a->len == a->cap) {
        int64_t cap = a->cap * 2 + 4;
        if (cap > INT32_MAX) oo_fail("array is too large", at);
        unsigned char *data = oo_alloc((size_t)cap * a->esize);
        if (a->len) memcpy(data, a->data, (size_t)a->len * a->esize);
        a->data = data;
        a->cap = cap;
    }
    return a->data + (size_t)a->len++ * a->esize;
}
OO_FN void oo_array_remove(oo_array *a, int64_t i, int at) {
    unsigned char *p = oo_array_at(a, i, at);
    if (a->fixed) oo_fail("a fixed-size array cannot change length", at);
    memmove(p, p + a->esize, (size_t)(a->len - i - 1) * a->esize);
    a->len--;
    memset(a->data + (size_t)a->len * a->esize, 0, a->esize);
}
OO_FN void oo_array_clear(oo_array *a, int at) {
    oo_nn(a, at);
    if (a->fixed) oo_fail("a fixed-size array cannot change length", at);
    if (a->len) memset(a->data, 0, (size_t)a->len * a->esize);
    a->len = 0;
}
/* Both ends are included; `a[i..i-1]` is empty. */
OO_FN oo_array *oo_array_slice(const oo_array *a, int64_t lo, int64_t hi, int at) {
    oo_nn(a, at);
    if (lo < 0 || lo > a->len || hi >= a->len || hi < lo - 1) oo_fail("slice out of range", at);
    oo_array *r = oo_array_new(a->esize, hi - lo + 1, false);
    if (r->len) memcpy(r->data, a->data + (size_t)lo * a->esize, (size_t)r->len * a->esize);
    return r;
}
OO_FN oo_array *oo_str_chars(const char *s, int at) {
    oo_array *a = oo_array_new(sizeof(uint32_t), 0, false);
    while (*s) {
        unsigned char c = (unsigned char)*s++;
        uint32_t v = c < 0x80 ? c : c < 0xE0 ? c & 0x1F : c < 0xF0 ? c & 0x0F : c & 0x07;
        while (((unsigned char)*s & 0xC0) == 0x80) v = (v << 6) | ((unsigned char)*s++ & 0x3F);
        *(uint32_t *)oo_array_push(a, at) = v;
    }
    return a;
}

/* ---- dictionaries: insertion order kept, hashed lookup ---- */
typedef struct {
    oo_array *keys, *vals;
    int32_t *slots;
    int64_t nslots;
    bool str;
    uint32_t vsize;
} oo_dict;

OO_FN oo_dict *oo_dict_new(bool str, size_t vsize) {
    oo_dict *d = oo_alloc(sizeof *d);
    d->str = str;
    d->vsize = (uint32_t)vsize;
    d->keys = oo_array_new(sizeof(uint64_t), 0, false);
    d->vals = oo_array_new(sizeof(void *), 0, false);
    return d;
}
OO_FN uint64_t oo_hash(const oo_dict *d, uint64_t k) {
    if (d->str) {
        uint64_t h = 1469598103934665603u;
        for (const char *s = (const char *)(uintptr_t)k; *s; s++) h = (h ^ (unsigned char)*s) * 1099511628211u;
        return h;
    }
    k *= 0x9E3779B97F4A7C15u;
    return k ^ (k >> 32);
}
OO_FN int64_t oo_dict_find(const oo_dict *d, uint64_t k) {
    if (!d->nslots) return -1;
    uint64_t mask = (uint64_t)d->nslots - 1;
    for (uint64_t h = oo_hash(d, k) & mask;; h = (h + 1) & mask) {
        int32_t s = d->slots[h];
        if (!s) return -1;
        uint64_t other = ((uint64_t *)d->keys->data)[s - 1];
        if (d->str ? !oo_strcmp((const char *)(uintptr_t)other, (const char *)(uintptr_t)k) : other == k) return s - 1;
    }
}
OO_FN void oo_dict_place(oo_dict *d, int64_t index) {
    uint64_t mask = (uint64_t)d->nslots - 1;
    uint64_t h = oo_hash(d, ((uint64_t *)d->keys->data)[index]) & mask;
    while (d->slots[h]) h = (h + 1) & mask;
    d->slots[h] = (int32_t)index + 1;
}
OO_FN void oo_dict_index(oo_dict *d, int64_t n) {
    d->slots = oo_alloc((size_t)n * sizeof *d->slots);
    d->nslots = n;
    for (int64_t i = 0; i < d->keys->len; i++) oo_dict_place(d, i);
}
OO_FN void *oo_dict_slot(oo_dict *d, uint64_t k, bool insert, int at) {
    oo_nn(d, at);
    int64_t i = oo_dict_find(d, k);
    if (i >= 0) return ((void **)d->vals->data)[i];
    if (!insert) oo_fail("key not found", at);
    void *box = oo_alloc(d->vsize);
    *(uint64_t *)oo_array_push(d->keys, at) = k;
    *(void **)oo_array_push(d->vals, at) = box;
    if (d->keys->len * 2 > d->nslots) oo_dict_index(d, d->nslots ? d->nslots * 2 : 8);
    else oo_dict_place(d, d->keys->len - 1);
    return box;
}
OO_FN bool oo_dict_has(const oo_dict *d, uint64_t k, int at) {
    oo_nn(d, at);
    return oo_dict_find(d, k) >= 0;
}
OO_FN bool oo_dict_remove(oo_dict *d, uint64_t k, int at) {
    oo_nn(d, at);
    int64_t i = oo_dict_find(d, k);
    if (i < 0) return false;
    oo_array_remove(d->keys, i, at);
    oo_array_remove(d->vals, i, at);
    oo_dict_index(d, d->nslots);
    return true;
}
OO_FN int32_t oo_dict_len(const oo_dict *d, int at) {
    oo_nn(d, at);
    return (int32_t)d->keys->len;
}

/* ---- printing ---- */
static OO_TLS bool oo_no_newline;
OO_FN void oo_end(void) { if (!oo_no_newline) oo_putc('\n'); }
OO_FN void oo_write_u64(uint64_t v) {
    char buf[21];
    int i = 20;
    buf[20] = 0;
    do { buf[--i] = (char)('0' + v % 10); v /= 10; } while (v);
    oo_write(buf + i);
}
OO_FN void oo_print_u64(uint64_t v) { oo_write_u64(v); oo_end(); }
OO_FN void oo_print_i64(int64_t v) {
    if (v < 0) oo_putc('-');
    oo_print_u64(v < 0 ? 0 - (uint64_t)v : (uint64_t)v);
}
OO_FN void oo_print_i8(int8_t v) { oo_print_i64(v); }
OO_FN void oo_print_i16(int16_t v) { oo_print_i64(v); }
OO_FN void oo_print_i32(int32_t v) { oo_print_i64(v); }
OO_FN void oo_print_u8(uint8_t v) { oo_print_u64(v); }
OO_FN void oo_print_u16(uint16_t v) { oo_print_u64(v); }
OO_FN void oo_print_u32(uint32_t v) { oo_print_u64(v); }
OO_FN void oo_print_bool(bool v) { oo_write(v ? "true" : "false"); oo_end(); }
OO_FN void oo_print_str(const char *v) { oo_write(v); oo_end(); }
OO_FN void oo_print_dec(int64_t v) {
    uint64_t m = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
    if (v < 0) oo_putc('-');
    oo_write_u64(m / 1000000);
    oo_putc('.');
    uint32_t f = (uint32_t)(m % 1000000), place = 100000;
    do { oo_putc((char)('0' + f / place)); f %= place; place /= 10; } while (f);
    oo_end();
}
#ifndef OO_PROFILE_BARE
/* Shortest text that reads back as the same value, always showing a point. */
OO_FN void oo_format_real(char *buf, size_t n, double v, bool single) {
    if (isfinite(v) && v == trunc(v) && fabs(v) < 1e15) {
        snprintf(buf, n, "%.1f", v);
        return;
    }
    for (int p = 1; p <= 17; p++) {
        snprintf(buf, n, "%.*g", p, v);
        if (single ? (float)strtod(buf, NULL) == (float)v : strtod(buf, NULL) == v) break;
    }
}
OO_FN void oo_print_f32(float v) { char b[64]; oo_format_real(b, sizeof b, v, true); oo_print_str(b); }
OO_FN void oo_print_f64(double v) { char b[64]; oo_format_real(b, sizeof b, v, false); oo_print_str(b); }
#endif
/* UTF-8 bytes of one character; returns how many. */
OO_FN int oo_encode(uint32_t c, char *out) {
    if (c == 0) return 0;
    if (c < 0x80) { out[0] = (char)c; return 1; }
    int n = c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    for (int i = n - 1; i > 0; i--) { out[i] = (char)(0x80 | (c & 0x3F)); c >>= 6; }
    out[0] = (char)((0xF00 >> n) | c);
    return n;
}
OO_FN void oo_print_char(uint32_t c) {
    char b[5];
    b[oo_encode(c, b)] = 0;
    oo_print_str(b);
}

/* ---- building strings ---- */
OO_FN size_t oo_bytes(const char *s) { size_t n = 0; while (s[n]) n++; return n; }
OO_FN const char *oo_copy(const char *s, size_t n) {
    char *r = oo_alloc(n + 1);
    for (size_t i = 0; i < n; i++) r[i] = s[i];
    r[n] = 0;
    return r;
}
OO_FN const char *oo_concat(const char *a, const char *b) {
    size_t x = oo_bytes(a), y = oo_bytes(b);
    char *r = oo_alloc(x + y + 1);
    for (size_t i = 0; i < x; i++) r[i] = a[i];
    for (size_t i = 0; i < y; i++) r[x + i] = b[i];
    r[x + y] = 0;
    return r;
}
OO_FN const char *oo_str_u64(uint64_t v) {
    char b[21];
    int i = 20;
    do { b[--i] = (char)('0' + v % 10); v /= 10; } while (v);
    return oo_copy(b + i, (size_t)(20 - i));
}
OO_FN const char *oo_str_i64(int64_t v) {
    return v < 0 ? oo_concat("-", oo_str_u64(0 - (uint64_t)v)) : oo_str_u64((uint64_t)v);
}
OO_FN const char *oo_str_dec(int64_t v) {
    uint64_t m = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
    char b[8];
    int n = 0;
    uint32_t f = (uint32_t)(m % 1000000), place = 100000;
    b[n++] = '.';
    do { b[n++] = (char)('0' + f / place); f %= place; place /= 10; } while (f);
    const char *whole = oo_concat(v < 0 ? "-" : "", oo_str_u64(m / 1000000));
    return oo_concat(whole, oo_copy(b, (size_t)n));
}
OO_FN const char *oo_str_bool(bool v) { return v ? "true" : "false"; }
OO_FN const char *oo_str_char(uint32_t c) {
    char b[4];
    return oo_copy(b, (size_t)oo_encode(c, b));
}
#ifndef OO_PROFILE_BARE
OO_FN const char *oo_str_f32(float v) { char b[64]; oo_format_real(b, sizeof b, v, true); return oo_copy(b, oo_bytes(b)); }
OO_FN const char *oo_str_f64(double v) { char b[64]; oo_format_real(b, sizeof b, v, false); return oo_copy(b, oo_bytes(b)); }
#endif

/* Positions count code points, like `.length`. */
OO_FN const char *oo_skip(const char *s, int64_t n) {
    while (n > 0 && *s) {
        s++;
        while (((unsigned char)*s & 0xC0) == 0x80) s++;
        n--;
    }
    return s;
}
OO_FN uint32_t oo_char_at(const char *s, int64_t i, int at) {
    oo_text *t = oo_info(s);
    if (i < 0 || i >= t->count) oo_fail("index out of range", at);
    const char *p = oo_position(s, t, i);
    unsigned char c = (unsigned char)*p++;
    uint32_t v = c < 0x80 ? c : c < 0xE0 ? c & 0x1F : c < 0xF0 ? c & 0x0F : c & 0x07;
    while (((unsigned char)*p & 0xC0) == 0x80) v = (v << 6) | ((unsigned char)*p++ & 0x3F);
    return v;
}
OO_FN const char *oo_substring(const char *s, int64_t lo, int64_t hi, int at) {
    oo_text *t = oo_info(s);
    if (lo < 0 || lo > t->count || hi >= t->count || hi < lo - 1) oo_fail("slice out of range", at);
    const char *a = oo_position(s, t, lo), *b = oo_position(s, t, hi + 1);
    return oo_copy(a, (size_t)(b - a));
}
OO_FN bool oo_starts(const char *s, const char *p) {
    while (*p) if (*s++ != *p++) return false;
    return true;
}
OO_FN const char *oo_find(const char *s, const char *p) {
    for (;; s++) {
        if (oo_starts(s, p)) return s;
        if (!*s) return 0;
    }
}
OO_FN bool oo_contains(const char *s, const char *p) { return oo_find(s, p) != 0; }
OO_FN bool oo_ends(const char *s, const char *p) {
    size_t a = oo_bytes(s), b = oo_bytes(p);
    return b <= a && !oo_strcmp(s + a - b, p);
}
OO_FN int32_t oo_index_of(const char *s, const char *p) {
    const char *f = oo_find(s, p);
    if (!f) return -1;
    int32_t n = 0;
    for (; s < f; s++) n += ((unsigned char)*s & 0xC0) != 0x80;
    return n;
}
OO_FN bool oo_space(char c) { return c == ' ' || (c >= '\t' && c <= '\r'); }
OO_FN const char *oo_trim(const char *s) {
    while (oo_space(*s)) s++;
    size_t n = oo_bytes(s);
    while (n && oo_space(s[n - 1])) n--;
    return oo_copy(s, n);
}
/* ASCII letters only. */
OO_FN const char *oo_recase(const char *s, bool upper) {
    char *r = (char *)oo_copy(s, oo_bytes(s));
    for (char *p = r; *p; p++)
        if (upper ? (*p >= 'a' && *p <= 'z') : (*p >= 'A' && *p <= 'Z')) *p ^= 32;
    return r;
}
/* An empty separator splits into characters. */
OO_FN oo_array *oo_split(const char *s, const char *sep, int at) {
    oo_array *a = oo_array_new(sizeof(char *), 0, false);
    size_t n = oo_bytes(sep);
    if (!n) {
        while (*s) {
            const char *next = oo_skip(s, 1);
            const char *piece = oo_copy(s, (size_t)(next - s));
            *(const char **)oo_array_push(a, at) = piece;
            s = next;
        }
        return a;
    }
    for (;;) {
        const char *f = oo_find(s, sep);
        const char *piece = oo_copy(s, f ? (size_t)(f - s) : oo_bytes(s));
        *(const char **)oo_array_push(a, at) = piece;
        if (!f) return a;
        s = f + n;
    }
}
/* Sizes first and copies once, so long inputs stay fast. */
OO_FN const char *oo_join(const oo_array *a, const char *sep, int at) {
    oo_nn(a, at);
    const char **p = (const char **)a->data;
    size_t total = 0, n = oo_bytes(sep);
    for (int64_t i = 0; i < a->len; i++) total += oo_bytes(p[i] ? p[i] : "") + (i ? n : 0);
    char *r = oo_alloc(total + 1), *w = r;
    for (int64_t i = 0; i < a->len; i++) {
        if (i) for (const char *s = sep; *s;) *w++ = *s++;
        for (const char *s = p[i] ? p[i] : ""; *s;) *w++ = *s++;
    }
    *w = 0;
    return r;
}
OO_FN const char *oo_replace(const char *s, const char *from, const char *to) {
    if (!*from) return s;
    return oo_join(oo_split(s, from, 0), to, 0);
}
OO_FN bool oo_parse_i64(const char *s, int64_t *out) {
    bool neg = *s == '-';
    if (neg) s++;
    if (!*s) return false;
    uint64_t v = 0, max = (uint64_t)INT64_MAX + neg;
    for (; *s; s++) {
        if (*s < '0' || *s > '9') return false;
        unsigned d = (unsigned)(*s - '0');
        if (v > (max - d) / 10) return false;
        v = v * 10 + d;
    }
    *out = neg ? (int64_t)(0 - v) : (int64_t)v;
    return true;
}
OO_FN bool oo_parse_dec(const char *s, int64_t *out) {
    bool neg = *s == '-';
    if (neg) s++;
    uint64_t v = 0, max = (uint64_t)INT64_MAX + neg;
    int digits = 0, places = -1;
    for (; *s; s++) {
        if (*s == '.' && places < 0 && digits) { places = 0; continue; }
        if (*s < '0' || *s > '9') return false;
        if (places >= 0 && ++places > 6) return false;
        unsigned d = (unsigned)(*s - '0');
        if (v > (max - d) / 10) return false;
        v = v * 10 + d;
        digits++;
    }
    if (!digits || places == 0) return false;
    for (int i = places < 0 ? 0 : places; i < 6; i++) {
        if (v > max / 10) return false;
        v *= 10;
    }
    *out = neg ? (int64_t)(0 - v) : (int64_t)v;
    return true;
}

/* ---- sorting and reversing ---- */
OO_FN void oo_array_reverse(oo_array *a, int at) {
    oo_nn(a, at);
    for (int64_t i = 0, j = a->len - 1; i < j; i++, j--)
        for (uint32_t k = 0; k < a->esize; k++) {
            unsigned char *x = a->data + (size_t)i * a->esize + k, *y = a->data + (size_t)j * a->esize + k, t = *x;
            *x = *y;
            *y = t;
        }
}
/* Heapsort: in place, no extra memory, no worst case. */
#define OO_SORT(S, T, LESS)                                                    \
    OO_FN void oo_sift_##S(T *v, int64_t i, int64_t n) {                       \
        for (int64_t c; (c = 2 * i + 1) < n; i = c) {                          \
            if (c + 1 < n && LESS(v[c], v[c + 1])) c++;                        \
            if (!LESS(v[i], v[c])) return;                                     \
            T t = v[i]; v[i] = v[c]; v[c] = t;                                 \
        }                                                                      \
    }                                                                          \
    OO_FN void oo_sort_##S(oo_array *a, int at) {                              \
        oo_nn(a, at);                                                          \
        T *v = (T *)a->data;                                                   \
        for (int64_t i = a->len / 2; i-- > 0;) oo_sift_##S(v, i, a->len);       \
        for (int64_t n = a->len - 1; n > 0; n--) {                             \
            T t = v[0]; v[0] = v[n]; v[n] = t;                                 \
            oo_sift_##S(v, 0, n);                                              \
        }                                                                      \
    }
#define OO_LT(a, b) ((a) < (b))
/* NaN sorts last. */
#define OO_LTF(a, b) ((a) < (b) || ((b) != (b) && (a) == (a)))
#define OO_LTS(a, b) (oo_strcmp(a, b) < 0)
OO_SORT(i8, int8_t, OO_LT)
OO_SORT(i16, int16_t, OO_LT)
OO_SORT(i32, int32_t, OO_LT)
OO_SORT(i64, int64_t, OO_LT)
OO_SORT(u8, uint8_t, OO_LT)
OO_SORT(u16, uint16_t, OO_LT)
OO_SORT(u32, uint32_t, OO_LT)
OO_SORT(u64, uint64_t, OO_LT)
OO_SORT(f32, float, OO_LTF)
OO_SORT(f64, double, OO_LTF)
OO_SORT(dec, int64_t, OO_LT)
OO_SORT(char, uint32_t, OO_LT)
OO_SORT(str, const char *, OO_LTS)

/* ---- random numbers and time ---- */
static OO_TLS uint64_t oo_seed;
OO_FN int64_t oo_clock_millis(void) {
#if defined(OO_PROFILE_BARE)
    return 0; /* no clock is assumed */
#elif defined(OO_HAVE_WINDOWS)
    return (int64_t)GetTickCount64();
#elif defined(_WIN32)
    extern __declspec(dllimport) unsigned long long __stdcall GetTickCount64(void);
    return (int64_t)GetTickCount64();
#else
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
#endif
}
OO_FN void oo_random_seed(uint64_t s) { oo_seed = s * 2 + 1; }
/* Both ends included. Not for security use. */
OO_FN int32_t oo_random(int32_t lo, int32_t hi, int at) {
    if (hi < lo) oo_fail("random() needs low <= high", at);
    if (!oo_seed) {
#ifndef OO_PROFILE_BARE
        oo_random_seed((uint64_t)time(NULL) ^ (uint64_t)oo_clock_millis());
#else
        oo_random_seed(1);
#endif
    }
    uint64_t range = (uint64_t)((int64_t)hi - lo) + 1, limit = UINT64_MAX - UINT64_MAX % range, r;
    do {
        oo_seed ^= oo_seed << 13;
        oo_seed ^= oo_seed >> 7;
        oo_seed ^= oo_seed << 17;
        r = oo_seed;
    } while (r >= limit);
    return (int32_t)(lo + (int64_t)(r % range));
}

/* ---- input, arguments and files ---- */
#ifndef OO_PROFILE_BARE
static int oo_argc;
static char **oo_argv;
OO_FN oo_array *oo_args(void) {
    oo_array *a = oo_array_new(sizeof(char *), oo_argc > 1 ? oo_argc - 1 : 0, false);
    for (int i = 1; i < oo_argc; i++) ((const char **)a->data)[i - 1] = oo_argv[i];
    return a;
}
OO_FN bool oo_parse_f64(const char *s, double *out) {
    if (!*s || oo_space(*s)) return false;
    char *end;
    *out = strtod(s, &end);
    return !*end;
}
/* Reads up to `stop` or the end. Null if nothing was left to read. */
OO_FN const char *oo_slurp(FILE *f, int stop, bool *has_nul) {
    size_t n = 0, cap = 128;
    char *b = malloc(cap);
    int c;
    if (!b) oo_fail("out of memory", 0);
    while ((c = getc(f)) != EOF && c != stop) {
        if (!c) *has_nul = true;
        if (n + 1 >= cap) {
            b = realloc(b, cap *= 2);
            if (!b) oo_fail("out of memory", 0);
        }
        b[n++] = (char)c;
    }
    if (stop == '\n' && n && b[n - 1] == '\r') n--;
    const char *r = (c == EOF && !n && stop != EOF) ? 0 : oo_copy(b, n);
    free(b);
    return r;
}
OO_FN const char *oo_read_line(void) {
    bool nul = false;
    fflush(stdout);
    return oo_slurp(stdin, '\n', &nul);
}
OO_FN const char *oo_read_file(const char *path, const char **out) {
    FILE *f = fopen(path, "rb");
    if (!f) return oo_concat("cannot open ", path);
    bool nul = false;
    const char *text = oo_slurp(f, EOF, &nul);
    bool bad = ferror(f) != 0;
    fclose(f);
    if (bad) return oo_concat("cannot read ", path);
    if (nul) return oo_concat("not a text file: ", path);
    *out = text;
    return 0;
}
OO_FN const char *oo_write_file(const char *path, const char *text, const char *mode) {
    FILE *f = fopen(path, mode);
    if (!f) return oo_concat("cannot open ", path);
    size_t n = oo_bytes(text);
    bool ok = fwrite(text, 1, n, f) == n;
    ok = fclose(f) == 0 && ok;
    return ok ? 0 : oo_concat("cannot write ", path);
}
OO_FN bool oo_file_exists(const char *path) {
    FILE *f = fopen(path, "rb");
    if (f) fclose(f);
    return f != 0;
}
OO_FN const char *oo_delete_file(const char *path) {
    return remove(path) ? oo_concat("cannot delete ", path) : 0;
}
#endif

/* A string from C is copied, so C can free or reuse its own. */
OO_FN const char *oo_from_c(const char *s) { return s ? oo_copy(s, oo_bytes(s)) : ""; }

/* ---- threads: separate heaps, text passed by copy ---- */
#ifdef OO_USE_THREADS
#include <pthread.h>
static void oo_setup(void);
typedef struct { const char *(*fn)(const char *); char *input, *result; pthread_t handle; bool waited; } oo_thread;
typedef struct oo_msg { struct oo_msg *next; char *text; } oo_msg;
typedef struct { pthread_cond_t ready; oo_msg *first, *last; bool closed; } oo_chan;
static pthread_mutex_t oo_lock = PTHREAD_MUTEX_INITIALIZER;
static oo_thread **oo_threads;
static oo_chan **oo_chans;
static int oo_nthreads, oo_nchans;

static char *oo_cdup(const char *s) {
    size_t n = oo_bytes(s) + 1;
    char *r = malloc(n);
    if (!r) oo_fail("out of memory", 0);
    memcpy(r, s, n);
    return r;
}
OO_FN __attribute__((noinline)) void oo_thread_body(oo_thread *t) {
    oo_setup();
    t->result = oo_cdup(t->fn(oo_copy(t->input, oo_bytes(t->input))));
}
OO_FN void *oo_thread_start(void *p) {
    oo_stack_base = __builtin_frame_address(0);
    oo_thread_body(p);
#ifdef OO_PROFILE_MANAGED
    for (size_t i = 0; i < oo_count; i++) free(oo_blocks[i].p);
    free(oo_blocks);
    free(oo_roots);
    oo_forget_texts();
#endif
    return 0;
}
OO_FN int32_t oo_thread_spawn(const char *(*fn)(const char *), const char *input, int at) {
    oo_thread *t = calloc(1, sizeof *t);
    if (!t) oo_fail("out of memory", at);
    t->fn = fn;
    t->input = oo_cdup(input);
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 8u * 1024 * 1024);
    fflush(stdout);
    if (pthread_create(&t->handle, &attr, oo_thread_start, t)) oo_fail("could not start a thread", at);
    pthread_attr_destroy(&attr);
    pthread_mutex_lock(&oo_lock);
    oo_threads = realloc(oo_threads, (size_t)(oo_nthreads + 1) * sizeof *oo_threads);
    if (!oo_threads) oo_fail("out of memory", at);
    oo_threads[oo_nthreads] = t;
    int id = oo_nthreads++;
    pthread_mutex_unlock(&oo_lock);
    return id;
}
OO_FN const char *oo_thread_wait(int32_t id, int at) {
    pthread_mutex_lock(&oo_lock);
    oo_thread *t = id >= 0 && id < oo_nthreads ? oo_threads[id] : 0;
    bool waited = t && t->waited;
    if (t) t->waited = true;
    pthread_mutex_unlock(&oo_lock);
    if (!t || waited) oo_fail("waitFor() needs a thread that has not been waited for", at);
    pthread_join(t->handle, 0);
    const char *r = oo_copy(t->result, oo_bytes(t->result));
    free(t->result);
    free(t->input);
    return r;
}
OO_FN int32_t oo_chan_new(int at) {
    oo_chan *c = calloc(1, sizeof *c);
    if (!c) oo_fail("out of memory", at);
    pthread_cond_init(&c->ready, 0);
    pthread_mutex_lock(&oo_lock);
    oo_chans = realloc(oo_chans, (size_t)(oo_nchans + 1) * sizeof *oo_chans);
    if (!oo_chans) oo_fail("out of memory", at);
    oo_chans[oo_nchans] = c;
    int id = oo_nchans++;
    pthread_mutex_unlock(&oo_lock);
    return id;
}
/* Returns with the lock held. */
OO_FN oo_chan *oo_chan_get(int32_t id, int at) {
    pthread_mutex_lock(&oo_lock);
    if (id < 0 || id >= oo_nchans) oo_fail("no such channel", at);
    return oo_chans[id];
}
OO_FN bool oo_chan_send(int32_t id, const char *text, int at) {
    oo_msg *m = calloc(1, sizeof *m);
    if (!m) oo_fail("out of memory", at);
    m->text = oo_cdup(text);
    oo_chan *c = oo_chan_get(id, at);
    bool open = !c->closed;
    if (open) {
        if (c->last) c->last->next = m; else c->first = m;
        c->last = m;
        pthread_cond_signal(&c->ready);
    }
    pthread_mutex_unlock(&oo_lock);
    if (!open) { free(m->text); free(m); }
    return open;
}
/* Waits for a message. Null once the channel is closed and empty. */
OO_FN const char *oo_chan_receive(int32_t id, int at) {
    oo_chan *c = oo_chan_get(id, at);
    while (!c->first && !c->closed) pthread_cond_wait(&c->ready, &oo_lock);
    oo_msg *m = c->first;
    if (m) {
        c->first = m->next;
        if (!c->first) c->last = 0;
    }
    pthread_mutex_unlock(&oo_lock);
    if (!m) return 0;
    const char *r = oo_copy(m->text, oo_bytes(m->text));
    free(m->text);
    free(m);
    return r;
}
OO_FN void oo_chan_close(int32_t id, int at) {
    oo_chan *c = oo_chan_get(id, at);
    c->closed = true;
    pthread_cond_broadcast(&c->ready);
    pthread_mutex_unlock(&oo_lock);
}
#endif

/* ---- TCP sockets, for text ---- */
#ifdef OO_USE_NET
#ifdef _WIN32
#define oo_shut closesocket
OO_FN void oo_net_init(void) {
    static bool done;
    WSADATA w;
    if (!done) done = !WSAStartup(MAKEWORD(2, 2), &w);
}
#else
#include <netdb.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>
#define oo_shut close
OO_FN void oo_net_init(void) {}
#endif
#ifndef MSG_NOSIGNAL
#define MSG_NOSIGNAL 0
#endif
OO_FN const char *oo_net_open(const char *host, int32_t port, bool server, int32_t *out) {
    oo_net_init();
    if (port < 0 || port > 65535) return "port must be from 0 to 65535";
    char service[8];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints, *list, *a;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    if (server) hints.ai_flags = AI_PASSIVE;
    if (getaddrinfo(*host ? host : 0, service, &hints, &list)) return oo_concat("unknown host ", host);
    int fd = -1;
    for (a = list; a; a = a->ai_next) {
        fd = (int)socket(a->ai_family, a->ai_socktype, a->ai_protocol);
        if (fd < 0) continue;
        if (server) {
#ifndef _WIN32
            int yes = 1;
            setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
#endif
            if (!bind(fd, a->ai_addr, (int)a->ai_addrlen) && !listen(fd, 16)) break;
        } else {
            if (!connect(fd, a->ai_addr, (int)a->ai_addrlen)) break;
        }
        oo_shut(fd);
        fd = -1;
    }
    freeaddrinfo(list);
    if (fd < 0) return server ? oo_concat("cannot listen on ", host) : oo_concat("cannot connect to ", host);
#ifdef SO_NOSIGPIPE
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
    *out = fd;
    return 0;
}
OO_FN const char *oo_net_accept(int32_t server, int32_t *out) {
    int fd = (int)accept(server, 0, 0);
    if (fd < 0) return "cannot accept a connection";
    *out = fd;
    return 0;
}
OO_FN int32_t oo_net_port(int32_t fd) {
    struct sockaddr_storage a;
    socklen_t n = sizeof a;
    if (getsockname(fd, (struct sockaddr *)&a, &n)) return 0;
    if (a.ss_family == AF_INET) return ntohs(((struct sockaddr_in *)&a)->sin_port);
    return ntohs(((struct sockaddr_in6 *)&a)->sin6_port);
}
OO_FN const char *oo_net_send(int32_t fd, const char *text) {
    size_t n = oo_bytes(text);
    while (n) {
        int sent = (int)send(fd, text, n > 65536 ? 65536 : (int)n, MSG_NOSIGNAL);
        if (sent <= 0) return "cannot send";
        text += sent;
        n -= (size_t)sent;
    }
    return 0;
}
/* Whatever has arrived, up to 4 KB. Empty when the other side has closed. */
OO_FN const char *oo_net_receive(int32_t fd, const char **out) {
    char b[4096];
    int n = (int)recv(fd, b, sizeof b, 0);
    if (n < 0) return "cannot receive";
    for (int i = 0; i < n; i++) if (!b[i]) return "received data that is not text";
    *out = oo_copy(b, (size_t)n);
    return 0;
}
OO_FN void oo_net_close(int32_t fd) { oo_shut(fd); }
#endif
