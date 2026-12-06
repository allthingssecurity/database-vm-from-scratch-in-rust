/* -2^63 / -1 done by the CPU's own divide instruction, with no check in
   between (in C this is undefined behaviour, which is the point: the
   machine decides). arm64 returns -2^63; x86-64 raises a fault (SIGFPE).
   cc -O0 -arch arm64 mindiv.c -o mindiv-arm && ./mindiv-arm
   cc -O0 -arch x86_64 mindiv.c -o mindiv-x86 && ./mindiv-x86 */
#include <stdint.h>
#include <stdio.h>

int main(void) {
  volatile int64_t a = INT64_MIN, b = -1;
  int64_t r = a / b;
  printf("%lld\n", (long long)r);
  return 0;
}
