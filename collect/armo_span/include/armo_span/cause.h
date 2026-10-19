// Tells armo which taken messages a published message is made from (design 21). The functions
// are empty: armo catches them by name or attaches a uprobe to them, and without armo a cause
// costs its calls. Call armo::cause before the publish, with the messages themselves: armo knows a
// message by the address it was taken into or is published from, so a copy is another message.
#ifndef ARMO_SPAN_CAUSE_H
#define ARMO_SPAN_CAUSE_H

#ifdef __cplusplus
extern "C" {
#endif

void armo_cause(const void * out, const void * in);
void armo_cause_take_key(const void * key);
void armo_cause_publish_key(const void * key);

#ifdef __cplusplus
}

#include <memory>
#include <type_traits>

namespace armo
{
namespace detail
{

template <class T>
struct is_owner : std::false_type
{
};
template <class T>
struct is_owner<std::shared_ptr<T>> : std::true_type
{
};
template <class T, class D>
struct is_owner<std::unique_ptr<T, D>> : std::true_type
{
};

template <class T>
const void * address(const T & m)
{
  if constexpr (std::is_pointer_v<T>) {
    return m;
  } else if constexpr (is_owner<T>::value) {
    return m.get();
  } else {
    return &m;
  }
}

}  // namespace detail

// `out` and each of `in` are a message, a pointer to one or a shared_ptr or unique_ptr holding
// one. The first of `in` is the primary input of a chain with basis primary.
template <class Out, class... In>
void cause(const Out & out, const In &... in)
{
  const void * o = detail::address(out);
  (armo_cause(o, detail::address(in)), ...);
}

}  // namespace armo
#endif

#endif  // ARMO_SPAN_CAUSE_H
