#include <stdio.h>
#include "events.h"
void repeat(int times, Handler handler) { for (int i = 0; i < times; i++) handler(i); }
int combine(int a, int b, int (*op)(int, int)) { return op(a, b); }
void each_name(void (*visit)(const char *, int)) {
    char buffer[16];
    for (int i = 0; i < 3; i++) { snprintf(buffer, sizeof buffer, "item%d", i); visit(buffer, i); }
}
int measure(Point p, int (*length)(Point)) { return length(p); }
void maybe(void (*handler)(void)) { if (handler) handler(); else puts("no handler"); fflush(stdout); }
