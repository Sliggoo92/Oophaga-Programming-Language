#include <stdio.h>
#include <stdlib.h>
#include "shapes.h"

struct Counter { int n; };
float vec_dot(Vec a, Vec b) { return a.x * b.x + a.y * b.y; }
Line make_line(Point from, Point to) { Line l = { from, to, { 7, 8 } }; return l; }
void fill_squares(int *values, size_t count) { for (size_t i = 0; i < count; i++) values[i] = (int)(i * i); }
Counter *counter_new(void) { return calloc(1, sizeof(Counter)); }
int counter_next(Counter *c) { return ++c->n; }
void counter_free(Counter *c) { free(c); }
const char *shapes_greeting(const char *who) { static char b[64]; snprintf(b, sizeof b, "hello %s", who); return b; }
void on_event(Callback cb) { cb(1); }
