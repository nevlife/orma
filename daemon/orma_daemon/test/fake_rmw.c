// A stand-in librmw_implementation.so for accuracy.py's ros_calls case: rmw_take_with_info, which
// returns RMW_RET_OK and leaves `taken` and the message info as the caller set them.
#include <stdbool.h>

int rmw_take_with_info(
  const void * subscription, void * ros_message, bool * taken, void * message_info,
  void * allocation)
{
  (void)subscription;
  (void)ros_message;
  (void)taken;
  (void)message_info;
  (void)allocation;
  return 0;
}
