#ifndef RT_ASSERT_H
#define RT_ASSERT_H
void rt_assert_fail(const char* expr, const char* file, int line) __attribute__((noreturn));
#ifdef NDEBUG
#define assert(x) ((void)0)
#else
#define assert(x) ((x) ? (void)0 : rt_assert_fail(#x, __FILE__, __LINE__))
#endif
#endif
