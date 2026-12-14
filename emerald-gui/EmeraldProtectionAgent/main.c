#include <stdlib.h>

#if DEBUG
// Debug unit tests link the last officially generated Rust package. If that
// package predates this entry point, keep the never-launched test artifact
// fail-closed. Release always strong-links the freshly built Universal Rust
// archive below.
static int debug_agent_unavailable(void) {
    return 78;
}
#else
extern int emerald_protection_agent_main(void);
#endif

int main(void) {
#if DEBUG
    return debug_agent_unavailable();
#else
    return emerald_protection_agent_main();
#endif
}
