// armo::cause hands armo_cause the address of each message, however the caller holds it. This
// executable's armo_cause comes before libarmo_span.so's.
#include "armo_span/cause.h"

#include <cstdio>
#include <memory>
#include <utility>
#include <vector>

struct Msg
{
  int v;
};

using Call = std::pair<const void *, const void *>;
static std::vector<Call> calls;

extern "C" void armo_cause(const void * out, const void * in)
{
  calls.emplace_back(out, in);
}

int main()
{
  Msg out{0};
  Msg a{1};
  auto b = std::make_shared<const Msg>(Msg{2});
  auto c = std::make_unique<Msg>(Msg{3});
  Msg * d = c.get();
  const Msg * e = &a;
  armo::cause(out, a, b, c, d, e);
  auto u = std::make_unique<Msg>();
  armo::cause(u, b);
  const std::vector<Call> want = {
    {&out, &a}, {&out, b.get()}, {&out, c.get()}, {&out, d}, {&out, &a}, {u.get(), b.get()},
  };
  if (calls != want) {
    std::fprintf(stderr, "armo_cause got other addresses\n");
    return 1;
  }
  std::printf("ok\n");
  return 0;
}
