#include <stddef.h>
typedef struct Point { int x, y; } Point;
typedef void (*Handler)(int value);

void repeat(int times, Handler handler);
int combine(int a, int b, int (*op)(int, int));
void each_name(void (*visit)(const char *name, int index));
int measure(Point p, int (*length)(Point));
void maybe(void (*handler)(void));
