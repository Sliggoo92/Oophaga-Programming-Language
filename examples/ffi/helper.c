#include <stdint.h>
#include <stdlib.h>

struct vec { double x, y; };
double vec_dot(struct vec a, struct vec b) { return a.x * b.x + a.y * b.y; }
void fill(int32_t *values, int32_t count) { for (int i = 0; i < count; i++) values[i] = i * i; }
int32_t *counter_new(void) { return calloc(1, sizeof(int32_t)); }
int32_t counter_next(int32_t *c) { return ++*c; }
void counter_free(int32_t *c) { free(c); }
const char *greeting(const char *name) { (void)name; return "hello from C"; }
