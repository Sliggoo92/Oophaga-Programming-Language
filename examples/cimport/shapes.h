#ifndef SHAPES_H
#define SHAPES_H
#include <stddef.h>
#include <stdint.h>

#define SHAPES_MAX 16
#define SHAPES_HALF (0.5f)
#define SHAPES_NAME "shapes"
#define SHAPES_FLAGS (1 << 4)
#define ORIGIN ((Vec){ 0, 0 })
#define SHAPES_SQUARE(x) ((x) * (x))

typedef enum { SIDE_LEFT, SIDE_RIGHT = 5, SIDE_TOP } Side;
typedef struct Vec { float x, y; } Vec;
typedef Vec Point;
typedef struct { Vec from; Vec to; int tag[2]; } Line;
typedef struct Counter Counter;
typedef void (*Callback)(int);

float vec_dot(Vec a, Vec b);
Line make_line(Point from, Point to);
void fill_squares(int *values, size_t count);
Counter *counter_new(void);
int counter_next(Counter *c);
void counter_free(Counter *c);
const char *shapes_greeting(const char *who);
void on_event(Callback cb);
int logf_like(const char *format, ...);
static inline int twice(int x) { return x * 2; }
#endif
