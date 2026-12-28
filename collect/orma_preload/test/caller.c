// Calls the caught functions a known number of times under LD_PRELOAD=liborma_preload.so and
// checks its own shared memory file: exact table counts across threads, nested and recursive
// callbacks, dispatch after rcl_wait, gated forms, callback code words, stamps, string cuts, depth,
// table, ring and slot overflow, slot reuse, and fork. Run with ORMA_THREADS=8.
//
//     caller                       the ROS checks
//     caller asan                  the same but malloc attribution, with libasan.so preloaded first
//     caller flux-global STUB     flux events of a stub loaded RTLD_GLOBAL
//     caller flux-local STUB      the same loaded RTLD_LOCAL, as Python loads libflux_ffi
//     caller flux-none STUB       a stub without flux_trace_contract_3: no events
//     caller nofile                the first event with every descriptor in use: no file, no crash
//     caller rclcpp-local STUB     rclcpp in a library of another name, loaded RTLD_LOCAL
//     caller cyclone11 STUB       the arguments of Cyclone DDS 11, which the shim does not read
//     caller collect CUDA DDS DELIVERY  spans, stub CUDA and DDS calls with their options off and
//                                  on, and the delivery points: stub anchors, librcl's loan calls
//                                  and librmw_implementation's publish and take
#define _GNU_SOURCE
#include "orma_preload/cuda_api.h"
#include "orma_preload/orma_events.h"
#include "orma_preload/orma_shm.h"
#include "orma_preload/orma_tracepoints.h"
#include "orma_span/span.h"
#include "tracetools/tracetools.h"

#include <dlfcn.h>
#include <fcntl.h>
#include <glob.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

typedef struct rcl_wait_set_s rcl_wait_set_t;
int rcl_wait(rcl_wait_set_t * wait_set, int64_t timeout);

#define CHECK(c)                                                            \
  do {                                                                      \
    if (!(c)) {                                                             \
      fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #c); \
      exit(1);                                                              \
    }                                                                       \
  } while (0)

#define ROUNDS UINT64_C(500)
#define WORKERS 4

static orma_shm_header * header;
static int fd;
// ASan's allocator, preloaded first, serves the process: the shim sees no malloc.
static int asan;

static orma_thread_slot * slot_at(uint32_t i)
{
  return (orma_thread_slot *)((uint8_t *)header + header->header_size +
                              (size_t)i * header->thread_size);
}

static orma_thread_slot * slot_of(uint32_t tid)
{
  for (uint32_t i = 0; i < header->n_threads; i++) {
    orma_thread_slot * s = slot_at(i);
    if (s->tid == tid && s->state != ORMA_THREAD_FREE) {
      return s;
    }
  }
  return NULL;
}

static const orma_table_entry * row(
  const orma_thread_slot * s, uint16_t kind, uint16_t src, uint32_t entry, uint64_t key)
{
  const orma_table_entry * t = (const orma_table_entry *)(s + 1);
  for (uint32_t i = 0; i < header->table_entries; i++) {
    if (t[i].kind == kind && t[i].src == src && t[i].entry == entry && t[i].key == key) {
      return &t[i];
    }
  }
  return NULL;
}

static uint64_t count(const orma_thread_slot * s, uint16_t kind, uint64_t key)
{
  const orma_table_entry * e = row(s, kind, ORMA_SRC_ROS, 0, key);
  if (e == NULL) {
    return 0;
  }
  uint64_t hist = 0;
  for (int b = 0; b < ORMA_BUCKETS; b++) {
    hist += e->hist[b];
  }
  CHECK(hist == e->count && e->max <= e->sum);
  return e->count;
}

// Calls fn on each record in the slot's ring between tail and head.
static void each_record(
  const orma_thread_slot * s, void (*fn)(const orma_record *, void *), void * arg)
{
  const uint8_t * ring = (const uint8_t *)s + orma_ring_offset(header->table_entries);
  uint64_t head = __atomic_load_n(&s->ring_head, __ATOMIC_ACQUIRE);
  for (uint64_t at = s->ring_tail; at < head;) {
    const orma_record * r = (const orma_record *)(ring + at % header->ring_bytes);
    CHECK(r->len % 8 == 0 && r->len >= 8);
    if (r->event != ORMA_EV_PAD) {
      fn(r, arg);
    }
    at += r->len;
  }
}

struct tally
{
  uint64_t key;
  uint16_t event;
  uint64_t n;
};

static void tally_one(const orma_record * r, void * arg)
{
  struct tally * t = arg;
  uint64_t first;
  memcpy(&first, r + 1, sizeof first);
  if (r->event == t->event && (t->key == 0 || first == t->key)) {
    t->n++;
  }
}

static uint64_t records(const orma_thread_slot * s, uint16_t event, uint64_t key)
{
  struct tally t = {.key = key, .event = event};
  each_record(s, tally_one, &t);
  return t.n;
}

static const orma_record * last;
static void keep_last(const orma_record * r, void * arg)
{
  if (r->event == *(uint16_t *)arg) {
    last = r;
  }
}

static const orma_record * last_record(const orma_thread_slot * s, uint16_t event)
{
  last = NULL;
  each_record(s, keep_last, &event);
  CHECK(last != NULL);
  return last;
}

static void open_own_file(void)
{
  char pattern[64];
  snprintf(pattern, sizeof pattern, "/dev/shm/orma.%d.*", (int)getpid());
  glob_t g;
  CHECK(glob(pattern, 0, NULL, &g) == 0 && g.gl_pathc == 1);
  fd = open(g.gl_pathv[0], O_RDWR | O_CLOEXEC);
  CHECK(fd >= 0);
  globfree(&g);
  off_t size = lseek(fd, 0, SEEK_END);
  header = mmap(NULL, (size_t)size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
  CHECK(
    header != MAP_FAILED && header->magic == ORMA_SHM_MAGIC && header->pid == (uint32_t)getpid());
  CHECK(header->n_threads == 8 && header->backend == ORMA_BACKEND_SHM);
  CHECK((size_t)size == header->header_size + (size_t)header->n_threads * header->thread_size);
}

static void reader_lock(short type)
{
  struct flock fl = {.l_type = type, .l_whence = SEEK_SET, .l_start = ORMA_LOCK_READER, .l_len = 1};
  CHECK(fcntl(fd, F_OFD_SETLK, &fl) == 0);
}

#define K(n) ((const void *)(uintptr_t)(n))

static uint32_t worker_tids[WORKERS];

static void * worker(void * arg)
{
  int i = (int)(intptr_t)arg;
  worker_tids[i] = (uint32_t)gettid();
  const void * a = K(0x1000 + i);
  const void * b = K(0x2000 + i);
  const void * c = K(0x3000 + i);
  for (uint64_t r = 0; r < ROUNDS; r++) {
    ros_trace_callback_start(a, false);
    ros_trace_callback_start(b, false);
    ros_trace_callback_end(b);
    ros_trace_callback_start(b, true);
    ros_trace_callback_end(b);
    ros_trace_callback_end(a);
    ros_trace_callback_start(c, false);
    ros_trace_callback_start(c, false);
    ros_trace_callback_end(c);
    ros_trace_callback_end(c);
  }
  return NULL;
}

static void check_workers(void)
{
  pthread_t t[WORKERS];
  for (int i = 0; i < WORKERS; i++) {
    pthread_create(&t[i], NULL, worker, (void *)(intptr_t)i);
  }
  for (int i = 0; i < WORKERS; i++) {
    pthread_join(t[i], NULL);
  }
  for (int i = 0; i < WORKERS; i++) {
    orma_thread_slot * s = slot_of(worker_tids[i]);
    CHECK(s != NULL && s->state == ORMA_THREAD_EXITED && s->depth == 0 && s->cur_cb == 0);
    CHECK(count(s, ORMA_AGG_CALLBACK, 0x1000 + i) == ROUNDS);
    CHECK(count(s, ORMA_AGG_CALLBACK, 0x2000 + i) == 2 * ROUNDS);
    CHECK(count(s, ORMA_AGG_CALLBACK, 0x3000 + i) == 2 * ROUNDS);
    CHECK(count(s, ORMA_AGG_CALLBACK, 0x1000 + (i + 1) % WORKERS) == 0);
    CHECK(records(s, ORMA_EV_CALLBACK_START, 0x2000 + i) == 2 * ROUNDS);
    CHECK(records(s, ORMA_EV_CALLBACK_END, 0) == 5 * ROUNDS);
    CHECK(s->ring_drops == 0 && s->table_overflow == 0 && s->depth_overflow == 0);
  }
}

// The main thread: rcl_wait goes on to librcl (which refuses the NULL wait set) and the next
// callback measures dispatch from its return; the other functions with their fields.
static void check_fields(void)
{
  orma_thread_slot * s = slot_of((uint32_t)gettid());
  CHECK(s != NULL && s->state == ORMA_THREAD_LIVE);
  CHECK(rcl_wait(NULL, 5) == 11);
  ros_trace_callback_start(K(0xD), false);
  CHECK(s->depth == 1 && s->cur_cb == 0xD && s->cur_src == ORMA_SRC_ROS);
  ros_trace_callback_end(K(0xD));
  CHECK(count(s, ORMA_AGG_DISPATCH, 0xD) == 1 && count(s, ORMA_AGG_CALLBACK, 0xD) == 1);
  CHECK(count(s, ORMA_AGG_WAIT, 0) == 1);
  const orma_ev_rcl_wait_exit * exit_ev = (const void *)(last_record(s, ORMA_EV_RCL_WAIT_EXIT) + 1);
  CHECK(exit_ev->ret == 11);
  // rclpy waits on a new wait set each time: the thread's first one keys all its wait rows.
  static uint64_t set_a[64], set_b[64];
  CHECK(rcl_wait((rcl_wait_set_t *)set_a, 5) == 900 && rcl_wait((rcl_wait_set_t *)set_b, 5) == 900);
  CHECK(
    count(s, ORMA_AGG_WAIT, (uint64_t)set_a) == 2 && count(s, ORMA_AGG_WAIT, (uint64_t)set_b) == 0);

#if ORMA_TP_GATES
  CHECK(ros_trace_enabled_rclcpp_callback_register());
  ros_trace_do_rclcpp_callback_register(K(0xE), "void on_message(int)");
#else
  ros_trace_rclcpp_callback_register(K(0xE), "void on_message(int)");
#endif
  const orma_record * r = last_record(s, ORMA_EV_RCLCPP_CALLBACK_REGISTER);
  CHECK(
    strcmp(
      (const char *)(r + 1) + sizeof(orma_ev_rclcpp_callback_register), "void on_message(int)") ==
    0);

  uint64_t words[6] = {0, 8, 16, 24, 32, 40};
  ros_trace_rclcpp_subscription_callback_added(K(0x5), words);
  const orma_ev_callback_code * code = (const void *)(last_record(s, ORMA_EV_CALLBACK_CODE) + 1);
  CHECK(code->callback == (uintptr_t)words);
  CHECK(code->words[0] == 24 && code->words[1] == 16 && code->words[2] == 32);
  CHECK(code->words[3] == 40 && code->words[4] == 8);

  // A handle 16 bytes before an unreadable page: the words past it read as 0, without a fault.
  long page = sysconf(_SC_PAGESIZE);
  uint8_t * two = mmap(NULL, 2 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  CHECK(two != MAP_FAILED && mprotect(two + page, page, PROT_NONE) == 0);
  uint64_t * edge = (uint64_t *)(two + page - 16);
  edge[1] = 77;
  ros_trace_rclcpp_timer_callback_added(K(0x6), edge);
  code = (const void *)(last_record(s, ORMA_EV_CALLBACK_CODE) + 1);
  CHECK(code->words[4] == 77 && code->words[0] == 0 && code->words[3] == 0);

  uint64_t message[2] = {0x1122334455667788u, 0};
  ros_trace_rcl_publish(K(0x7), message);
  const orma_ev_publish * pub = (const void *)(last_record(s, ORMA_EV_RCL_PUBLISH) + 1);
  CHECK(pub->publisher == 0x7 && pub->stamp == message[0]);
  // orma records takes at the rmw call's return, not at this point.
  ros_trace_rmw_take(K(0x8), message, 42, false);
  CHECK(records(s, ORMA_EV_RMW_TAKE, 0) == 0);

  char name[300];
  memset(name, 'n', sizeof name - 1);
  name[sizeof name - 1] = '\0';
  ros_trace_rcl_node_init(K(0x9), K(0xA), name, "/ns");
  r = last_record(s, ORMA_EV_RCL_NODE_INIT);
  const char * strs = (const char *)(r + 1) + sizeof(orma_ev_rcl_node_init);
  CHECK(r->flags == ORMA_RECORD_TRUNCATED && strlen(strs) == ORMA_STRING_MAX - 1);
  CHECK(strcmp(strs + ORMA_STRING_MAX, "/ns") == 0 && r->len % 8 == 0);

  if (asan) {
    return;
  }
  // malloc attribution, switched on by the reader: inside a callback to its key, outside to 0.
  __atomic_store_n(&header->options, ORMA_OPTION_MALLOC, __ATOMIC_RELAXED);
  ros_trace_callback_start(K(0xF), false);
  void * volatile p = malloc(1000);
  free(p);
  ros_trace_callback_end(K(0xF));
  p = malloc(3000);
  __atomic_store_n(&header->options, 0, __ATOMIC_RELAXED);
  free(p);
  const orma_table_entry * in = row(s, ORMA_AGG_ALLOC, ORMA_SRC_ROS, 0, 0xF);
  const orma_table_entry * out = row(s, ORMA_AGG_ALLOC, 0, 0, 0);
  CHECK(in != NULL && in->count == 1 && in->sum >= 1000 && in->sum < 1100);
  CHECK(row(s, ORMA_AGG_FREE, ORMA_SRC_ROS, 0, 0xF)->sum == in->sum);
  CHECK(
    out != NULL && out->count == 1 && out->sum >= 3000 && row(s, ORMA_AGG_FREE, 0, 0, 0) == NULL);
}

static void * nest_deep(void * arg)
{
  (void)arg;
  for (int k = 0; k < 20; k++) {
    ros_trace_callback_start(K(0x100 + k), false);
  }
  orma_thread_slot * s = slot_of((uint32_t)gettid());
  CHECK(s->depth == 20 && s->depth_overflow == 4 && s->cur_cb == 0x100 + 15);
  for (int k = 19; k >= 0; k--) {
    ros_trace_callback_end(K(0x100 + k));
  }
  CHECK(s->depth == 0 && s->cur_cb == 0);
  for (int k = 0; k < 16; k++) {
    CHECK(count(s, ORMA_AGG_CALLBACK, 0x100 + k) == 1);
  }
  for (int k = 16; k < 20; k++) {
    CHECK(count(s, ORMA_AGG_CALLBACK, 0x100 + k) == 0);
  }
  return NULL;
}

// A thread's slot is faulted in when the thread takes it, ring included, before the ring fills:
// the few records of a fresh slot touched only its first ring page.
static void check_resident(const orma_thread_slot * s)
{
  uintptr_t page = (uintptr_t)sysconf(_SC_PAGESIZE);
  uintptr_t from = (uintptr_t)s & ~(page - 1);
  size_t pages = ((uintptr_t)s + header->thread_size - from + page - 1) / page;
  unsigned char * resident = calloc(pages, 1);
  CHECK(mincore((void *)from, pages * page, resident) == 0);
  for (size_t i = 0; i < pages; i++) {
    CHECK(resident[i] & 1);
  }
  free(resident);
}

static void * many_keys(void * arg)
{
  (void)arg;
  for (int k = 0; k < 130; k++) {
    ros_trace_callback_start(K(0x200 + k), false);
    ros_trace_callback_end(K(0x200 + k));
  }
  orma_thread_slot * s = slot_of((uint32_t)gettid());
  uint64_t rows = 0;
  for (int k = 0; k < 130; k++) {
    rows += count(s, ORMA_AGG_CALLBACK, 0x200 + k);
  }
  CHECK(rows == 128 && s->table_overflow == 2);
  check_resident(s);
  return NULL;
}

#define PAIRS 9000

static void * flood(void * arg)
{
  (void)arg;
  for (int k = 0; k < PAIRS; k++) {
    ros_trace_callback_start(K(0x300), false);
    ros_trace_callback_end(K(0x300));
  }
  orma_thread_slot * s = slot_of((uint32_t)gettid());
  // A start record is 32 bytes and an end record 24: whole pairs fill the ring to 8 bytes short.
  uint64_t fit = header->ring_bytes / 56;
  CHECK(s->ring_head - s->ring_tail == 56 * fit);
  CHECK(records(s, ORMA_EV_CALLBACK_START, 0) == fit && records(s, ORMA_EV_CALLBACK_END, 0) == fit);
  CHECK(s->ring_drops == 2 * (PAIRS - fit));
  CHECK(count(s, ORMA_AGG_CALLBACK, 0x300) == PAIRS);
  return NULL;
}

static void run(void * (*fn)(void *))
{
  pthread_t t;
  pthread_create(&t, NULL, fn, NULL);
  pthread_join(t, NULL);
}

static pthread_barrier_t all_live;

static void * touch(void * arg)
{
  (void)arg;
  ros_trace_rcl_take(NULL);
  return NULL;
}

static void * hold(void * arg)
{
  touch(arg);
  pthread_barrier_wait(&all_live);
  pthread_barrier_wait(&all_live);
  return NULL;
}

// The main thread keeps one of the 8 slots. Without a reader, threads reuse exited slots; 8
// threads alive together leave one uncounted; with a reader present exited slots wait for it.
static void check_slots(void)
{
  for (int i = 0; i < 20; i++) {
    run(touch);
  }
  CHECK(header->threads_overflow == 0);

  pthread_t t[8];
  pthread_barrier_init(&all_live, NULL, 9);
  for (int i = 0; i < 8; i++) {
    pthread_create(&t[i], NULL, hold, NULL);
  }
  pthread_barrier_wait(&all_live);
  CHECK(header->threads_overflow == 1);
  pthread_barrier_wait(&all_live);
  for (int i = 0; i < 8; i++) {
    pthread_join(t[i], NULL);
  }

  reader_lock(F_WRLCK);
  run(touch);
  CHECK(header->threads_overflow == 2);
  reader_lock(F_UNLCK);
  run(touch);
  CHECK(header->threads_overflow == 2);
}

// The child writes a file of its own and removes only that one at exit.
static void check_fork(void)
{
  pid_t child = fork();
  if (child == 0) {
    ros_trace_callback_start(K(0x400), false);
    ros_trace_callback_end(K(0x400));
    char pattern[64];
    snprintf(pattern, sizeof pattern, "/dev/shm/orma.%d.*", (int)getpid());
    glob_t g;
    exit(glob(pattern, 0, NULL, &g) == 0 && g.gl_pathc == 1 ? 0 : 1);
  }
  int status = 0;
  CHECK(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 0);
  char path[64];
  snprintf(
    path, sizeof path, "/dev/shm/orma.%d.%llu", (int)getpid(),
    (unsigned long long)header->starttime);
  CHECK(access(path, F_OK) == 0);
  snprintf(path, sizeof path, "/dev/shm/orma.%d.*", (int)child);
  glob_t g;
  CHECK(glob(path, 0, NULL, &g) == GLOB_NOMATCH);
}

static void check_nofile(void)
{
  struct rlimit was;
  CHECK(getrlimit(RLIMIT_NOFILE, &was) == 0);
  const struct rlimit none = {.rlim_cur = 0, .rlim_max = was.rlim_max};
  CHECK(setrlimit(RLIMIT_NOFILE, &none) == 0);
  ros_trace_callback_start(K(0x1), false);
  ros_trace_callback_end(K(0x1));
  CHECK(setrlimit(RLIMIT_NOFILE, &was) == 0);
  char pattern[64];
  snprintf(pattern, sizeof pattern, "/dev/shm/orma.%d.*", (int)getpid());
  glob_t g;
  CHECK(glob(pattern, 0, NULL, &g) == GLOB_NOMATCH);
}

static void check_rclcpp_local(const char * stub)
{
  void * lib = dlopen(stub, RTLD_NOW | RTLD_LOCAL);
  CHECK(lib != NULL);
  int (*stub_run)(void) = (int (*)(void))dlsym(lib, "stub_run");
  CHECK(stub_run() == 0);
  const orma_thread_slot * own = slot_of((uint32_t)gettid());
  CHECK(records(own, ORMA_EV_RCLCPP_GROUP_ADD_TIMER, 0) == 1);
}

static uint64_t flux_count(uint16_t kind, uint32_t entry, uint64_t key)
{
  const orma_table_entry * e = row(slot_of((uint32_t)gettid()), kind, ORMA_SRC_FLUX, entry, key);
  return e != NULL ? e->count : 0;
}

struct flux_tally
{
  uint64_t events;
  uint64_t commits;
  uint64_t last_stamp;
  uint64_t last_take_stamp;
  int strings_ok;
  int32_t wedged;
};

static void flux_one(const orma_record * r, void * arg)
{
  struct flux_tally * t = arg;
  if (r->event < ORMA_EV_FLUX_CHANNEL_INIT || r->event > ORMA_EV_FLUX_CALLBACK_INPUT) {
    return;
  }
  t->events++;
  if (r->event == ORMA_EV_FLUX_GPU_WEDGED) {
    t->wedged = ((const orma_ev_flux_gpu_wedged *)(r + 1))->result;
  }
  if (r->event == ORMA_EV_FLUX_COMMIT) {
    t->commits++;
    t->last_stamp = ((const orma_ev_flux_commit *)(r + 1))->stamp;
  }
  if (r->event == ORMA_EV_FLUX_TAKE) {
    t->last_take_stamp = ((const orma_ev_flux_take *)(r + 1))->stamp;
  }
  if (r->event == ORMA_EV_FLUX_ENDPOINT_INIT) {
    const char * s = (const char *)(r + 1) + sizeof(orma_ev_flux_endpoint_init);
    t->strings_ok = strcmp(s, "/orma_test/node") == 0 && strcmp(s + 16, "/key") == 0 &&
                    strcmp(s + 21, "/flux.v") == 0;
  }
}

#define FLUX_ROUNDS 200

static void check_flux(const char * mode, const char * stub)
{
  void * lib =
    dlopen(stub, RTLD_NOW | (strcmp(mode, "flux-global") == 0 ? RTLD_GLOBAL : RTLD_LOCAL));
  CHECK(lib != NULL);
  void (*stub_run)(int) = (void (*)(int))dlsym(lib, "stub_run");
  uint64_t (*stub_calls)(void) = (uint64_t(*)(void))dlsym(lib, "stub_calls");
  void (*stub_wedge)(int32_t) = (void (*)(int32_t))dlsym(lib, "stub_wedge");
  // A wedge is once per process and reaches the ring before arming, as init events do.
  __atomic_store_n(&header->armed, 0, __ATOMIC_RELAXED);
  stub_wedge(700);
  __atomic_store_n(&header->armed, 1, __ATOMIC_RELAXED);
  stub_run(FLUX_ROUNDS);
  CHECK(stub_calls() == 13 + 10 * FLUX_ROUNDS);

  struct flux_tally t = {0};
  each_record(slot_of((uint32_t)gettid()), flux_one, &t);
  if (strcmp(mode, "flux-none") == 0) {
    CHECK(t.events == 0 && flux_count(ORMA_AGG_CALLBACK, 1, 0xE0) == 0);
    return;
  }
  CHECK(t.events == 13 + 10 * FLUX_ROUNDS && t.commits == FLUX_ROUNDS && t.strings_ok);
  CHECK(t.wedged == 700);
  CHECK(t.last_stamp == (5u | ((uint64_t)FLUX_ROUNDS << 32)));
  const uint64_t take_ns = 0x5000000000u + FLUX_ROUNDS;
  CHECK(t.last_take_stamp == (take_ns / 1000000000u | (take_ns % 1000000000u) << 32));
  CHECK(flux_count(ORMA_AGG_CALLBACK, 1, 0xE0) == FLUX_ROUNDS);
  CHECK(flux_count(ORMA_AGG_CALLBACK, 3, 0xE2) == FLUX_ROUNDS);
  CHECK(flux_count(ORMA_AGG_DISPATCH, 1, 0xE0) == FLUX_ROUNDS);
  CHECK(flux_count(ORMA_AGG_DISPATCH, 3, 0xE2) == 0);
  CHECK(flux_count(ORMA_AGG_WAIT, 0, 0xE0) == FLUX_ROUNDS);
}

// Whether `f` is a function this process's liborma_preload.so defines, named `name` if given.
static int ours(void * f, const char * name)
{
  Dl_info at;
  return f != NULL && dladdr(f, &at) != 0 && strstr(at.dli_fname, "liborma_preload") != NULL &&
         (name == NULL || (at.dli_sname != NULL && strcmp(at.dli_sname, name) == 0));
}

static uint64_t count_records(uint16_t event)
{
  return records(slot_of((uint32_t)gettid()), event, 0);
}

static const char * span_name(const orma_record * r)
{
  return (const char *)(r + 1) + sizeof(orma_ev_span);
}

struct cuda_tally
{
  uint64_t n, by_api[ORMA_CUDA_API_COUNT], bytes, failed, slow, unseen, htod_from_buf, plane_2d;
};

static char host_buf[64];
static char plane_rows[32];

static void cuda_one(const orma_record * r, void * arg)
{
  struct cuda_tally * t = arg;
  if (r->event != ORMA_EV_CUDA_CALL) {
    return;
  }
  const orma_ev_cuda_call * c = (const void *)(r + 1);
  t->n++;
  t->by_api[c->api]++;
  t->bytes += c->bytes;
  t->failed += c->result != 0;
  t->slow += c->duration_ns >= 2000000;
  t->unseen += (c->sides & ORMA_CUDA_UNSEEN) != 0;
  uint32_t sides = c->sides & ~ORMA_CUDA_UNSEEN;
  t->htod_from_buf +=
    sides == ORMA_CU_DH && c->src == (uintptr_t)host_buf && c->bytes == sizeof host_buf;
  t->plane_2d += sides == ORMA_CU_DH && c->src == (uintptr_t)plane_rows && c->dst == 0x1000;
}

#define CUDA_WRAPPERS UINT64_C(55)
// Every entry is called once through each lookup.
#define PASSES UINT64_C(2)

static const orma_cuda_memcpy2d plane = {
  .src_type = 1,
  .src_host = plane_rows,
  .dst_type = 2,
  .dst_device = 0x1000,
  .width = 4,
  .height = 8};
static const orma_cuda_memcpy3d box = {.width = 2, .height = 3, .depth = 5};

// Bytes of one pass over every entry: 64 for each of 27 plain copies, allocs and registrations,
// 4 x 8 for each of 6 2D copies and 2 x 3 x 5 for each of 4 3D ones.
#define CUDA_PASS_BYTES UINT64_C(2040)

// Each entry through `lookup`, which must hand out orma's function of that name, and each call on
// to the stub's. The locals are the entries' parameter names.
static void cuda_pass(void * (*lookup)(const char *), const char * (*stub_last)(void))
{
  CUdeviceptr ddst = 0, dsrc = 0, dptr = 0, out = 0, *dptr_out = &out;
  void *hdst = host_buf, *hptr = host_buf, *host_out = NULL, **hptr_out = &host_out;
  const void * hsrc = host_buf;
  size_t count = sizeof host_buf;
  CUcontext ctx = NULL, dctx = NULL, sctx = NULL;
  CUstream stream = NULL;
  CUevent event = NULL;
  CUfunction f = NULL;
  CUgraphExec graph = NULL;
  const CUlaunchConfig * config = NULL;
  unsigned int gx = 1, gy = 1, gz = 1, bx = 1, by = 1, bz = 1, shared = 0, flags = 0;
  void ** kparams = NULL;
  void ** extra = NULL;
  const orma_cuda_memcpy2d * copy2d = &plane;
  const orma_cuda_memcpy3d * copy3d = &box;
#define CALL(name, api, bytes, dst, src, sides, params, args) \
  {                                                           \
    void * p = lookup(#name);                                 \
    CHECK(ours(p, #name));                                    \
    ((CUresult(*) params)p) args;                             \
    CHECK(strcmp(stub_last(), #name) == 0);                   \
  }
  ORMA_CUDA_FUNCTIONS(CALL)
#undef CALL
}

static void * global_lookup(const char * name)
{
  return dlsym(RTLD_DEFAULT, name);
}

static orma_cu_get_proc_address_v2 gpa;

// As cudart asks: the name without _v2, _ptds or _ptsz, and the per-thread flag for those two.
static void * driver_lookup(const char * name)
{
  char base[96];
  snprintf(base, sizeof base, "%s", name);
  uint64_t flags = 0;
  char * cut = strstr(base, "_pt");
  if (cut != NULL) {
    *cut = '\0';
    flags = ORMA_CU_PER_THREAD;
  }
  cut = strstr(base, "_v2");
  int version = cut != NULL || strcmp(base, "cuCtxSynchronize") != 0 ? 13000 : 2000;
  if (cut != NULL) {
    *cut = '\0';
  }
  void * p = NULL;
  int status = -1;
  CHECK(gpa(base, &p, version, flags, &status) == 0 && status == 0);
  return p;
}

static void check_cuda(const char * stub)
{
  void * lib = dlopen(stub, RTLD_NOW | RTLD_LOCAL);
  CHECK(lib != NULL);
  const char * (*stub_last)(void) = (const char * (*)(void))dlsym(lib, "stub_last");
  unsigned long (*stub_calls)(void) = (unsigned long (*)(void))dlsym(lib, "stub_calls");

  // cudart's way in: cuGetProcAddress from its own libcuda handle, then itself at 12000 as _v2.
  orma_cu_get_proc_address gpa_v1 = (orma_cu_get_proc_address)dlsym(lib, "cuGetProcAddress");
  CHECK(ours((void *)gpa_v1, "cuGetProcAddress"));
  void * p = NULL;
  CHECK(gpa_v1("cuGetProcAddress", &p, 12000, 0) == 0 && ours(p, "cuGetProcAddress_v2"));
  gpa = (orma_cu_get_proc_address_v2)p;
  CHECK(gpa_v1("cuGetProcAddress", &p, 11030, 0) == 0 && ours(p, "cuGetProcAddress"));
  CHECK(dlsym(lib, "cuGetProcAddress_v2") == (void *)gpa);
  CHECK(!ours(dlsym(lib, "stub_last"), NULL));

  // Off: straight to the stub, no record.
  CUdeviceptr d;
  CUresult (*alloc)(CUdeviceptr *, size_t) =
    (CUresult(*)(CUdeviceptr *, size_t))dlsym(lib, "cuMemAlloc_v2");
  CHECK(ours((void *)alloc, "cuMemAlloc_v2") && alloc(&d, 64) == 2);
  CHECK(strcmp(stub_last(), "cuMemAlloc_v2") == 0 && count_records(ORMA_EV_CUDA_CALL) == 0);

  __atomic_store_n(&header->options, ORMA_OPTION_GPU, __ATOMIC_RELAXED);
  unsigned long before = stub_calls();
  cuda_pass(global_lookup, stub_last);
  cuda_pass(driver_lookup, stub_last);
  CHECK(stub_calls() - before == PASSES * CUDA_WRAPPERS);
  __atomic_store_n(&header->options, 0, __ATOMIC_RELAXED);
  CHECK(alloc(&d, 64) == 2);

  struct cuda_tally t = {0};
  each_record(slot_of((uint32_t)gettid()), cuda_one, &t);
  CHECK(t.n == PASSES * CUDA_WRAPPERS && t.bytes == PASSES * CUDA_PASS_BYTES);
  CHECK(t.by_api[ORMA_CUDA_LAUNCH] == PASSES * 6 && t.by_api[ORMA_CUDA_GRAPH_LAUNCH] == PASSES * 2);
  CHECK(
    t.by_api[ORMA_CUDA_MEMCPY] == PASSES * 16 && t.by_api[ORMA_CUDA_MEMCPY_ASYNC] == PASSES * 14);
  CHECK(
    t.by_api[ORMA_CUDA_SYNC_STREAM] == PASSES * 2 && t.by_api[ORMA_CUDA_SYNC_CTX] == PASSES * 2);
  CHECK(t.by_api[ORMA_CUDA_SYNC_EVENT] == PASSES && t.by_api[ORMA_CUDA_ALLOC] == PASSES * 4);
  CHECK(t.by_api[ORMA_CUDA_FREE] == PASSES * 3 && t.by_api[ORMA_CUDA_ALLOC_HOST] == PASSES * 2);
  CHECK(t.by_api[ORMA_CUDA_FREE_HOST] == PASSES && t.by_api[ORMA_CUDA_HOST_REGISTER] == PASSES);
  CHECK(t.by_api[ORMA_CUDA_HOST_UNREGISTER] == PASSES);
  // The alloc made while off went by unrecorded, so every record says so.
  CHECK(t.unseen == t.n);
  // cuMemcpyHtoD_v2 and HtoDAsync_v2 with their per-thread variants; the 2D copies read the
  // descriptor's memory types and addresses.
  CHECK(t.htod_from_buf == PASSES * 4 && t.plane_2d == PASSES * 6);
  // cuMemAlloc_v2's error comes through; the stub's cuStreamSynchronize sleeps 2 ms.
  CHECK(t.failed == PASSES && t.slow >= PASSES);
}

typedef uintptr_t (*write1)(uintptr_t, uintptr_t);
typedef uintptr_t (*write2)(uintptr_t, uintptr_t, uintptr_t);
typedef uintptr_t (*write_ts_fn)(uintptr_t, uintptr_t, uintptr_t, uintptr_t);

static void check_dds(const char * stub)
{
  // Global: librcl's constructor loaded the default rmw's DDS library, RTLD_LOCAL, and a search of
  // the loaded objects would come to it before the stub.
  void * lib = dlopen(stub, RTLD_NOW | RTLD_GLOBAL);
  CHECK(lib != NULL);
  const char * (*stub_last)(void) = (const char * (*)(void))dlsym(lib, "stub_last");
  int32_t (*cyclone[3])(int32_t, const void *);
  const char * cyclone_names[3] = {"dds_write", "dds_writecdr", "dds_forwardcdr"};
  for (int i = 0; i < 3; i++) {
    cyclone[i] = (int32_t(*)(int32_t, const void *))dlsym(RTLD_DEFAULT, cyclone_names[i]);
    CHECK(ours((void *)cyclone[i], cyclone_names[i]));
  }
  write1 fast2 = (write1)dlsym(RTLD_DEFAULT, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPv");
  write2 fast2p = (write2)dlsym(
    RTLD_DEFAULT, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPvRNS_8fastrtps4rtps11WriteParamsE");
  write1 fast3 = (write1)dlsym(RTLD_DEFAULT, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPKv");
  write2 fast3p = (write2)dlsym(
    RTLD_DEFAULT, "_ZN8eprosima7fastdds3dds10DataWriter5writeEPKvRNS0_4rtps11WriteParamsE");
  CHECK(ours((void *)fast2, NULL) && ours((void *)fast2p, NULL));
  CHECK(ours((void *)fast3, NULL) && ours((void *)fast3p, NULL));
  // Fast DDS 2's write_w_timestamp with fastrtps::Time_t (rmw_publish's) and rtps::Time_t.
  const char * ts_names[2] = {
    "_ZN8eprosima7fastdds3dds10DataWriter17write_w_timestampEPvRKNS_8fastrtps4rtps16"
    "InstanceHandle_tERKNS4_6Time_tE",
    "_ZN8eprosima7fastdds3dds10DataWriter17write_w_timestampEPvRKNS_8fastrtps4rtps16"
    "InstanceHandle_tERKNS5_6Time_tE"};
  write_ts_fn fast2ts[2];
  for (int i = 0; i < 2; i++) {
    fast2ts[i] = (write_ts_fn)dlsym(RTLD_DEFAULT, ts_names[i]);
    CHECK(ours((void *)fast2ts[i], NULL));
  }

  int32_t (*write_ts)(int32_t, const void *, int64_t) =
    (int32_t(*)(int32_t, const void *, int64_t))dlsym(RTLD_DEFAULT, "dds_write_ts");
  CHECK(ours((void *)write_ts, "dds_write_ts"));

  for (int on = 0; on < 2; on++) {
    __atomic_store_n(&header->options, on ? ORMA_OPTION_DDS : 0, __ATOMIC_RELAXED);
    for (int i = 0; i < 3; i++) {
      CHECK(cyclone[i](0x1234 + i, NULL) == 0 && strcmp(stub_last(), cyclone_names[i]) == 0);
    }
    CHECK(write_ts(0x1234, NULL, 7) == 0 && strcmp(stub_last(), "dds_write_ts") == 0);
    CHECK(fast2(0xBEEF, 0) == 1 && fast2p(0xBEEF, 0, 0) == 1);
    CHECK(fast3(0xBEEF, 0) == 0 && fast3p(0xBEEF, 0, 0) == 0);
    CHECK(strstr(stub_last(), "EPKvRNS0_4rtps11WriteParamsE") != NULL);
    for (int i = 0; i < 2; i++) {
      CHECK(fast2ts[i](0xBEEF, 0, 0, 0) == 0 && strcmp(stub_last(), ts_names[i]) == 0);
    }
    CHECK(count_records(ORMA_EV_DDS_WRITE) == (on ? 10u : 0u));
  }
  __atomic_store_n(&header->options, 0, __ATOMIC_RELAXED);
  const orma_thread_slot * s = slot_of((uint32_t)gettid());
  CHECK(records(s, ORMA_EV_DDS_WRITE, 0x1234) == 2 && records(s, ORMA_EV_DDS_WRITE, 0x1235) == 1);
  CHECK(records(s, ORMA_EV_DDS_WRITE, 0xBEEF) == 6);
}

// The rmw calls reach the real librmw_implementation.so (librcl's), which loads the rmw and
// refuses the null publisher and subscription.
static void check_rmw(void)
{
  int32_t (*publish)(const void *, const void *, void *) =
    (int32_t(*)(const void *, const void *, void *))dlsym(RTLD_DEFAULT, "rmw_publish");
  int32_t (*take)(const void *, void *, bool *, void *, void *) = (int32_t(*)(
    const void *, void *, bool *, void *, void *))dlsym(RTLD_DEFAULT, "rmw_take_with_info");
  CHECK(ours((void *)publish, "rmw_publish") && ours((void *)take, "rmw_take_with_info"));
  for (int on = 0; on < 2; on++) {
    __atomic_store_n(&header->options, on ? ORMA_OPTION_RMW : 0, __ATOMIC_RELAXED);
    bool taken = true;
    CHECK(publish(NULL, NULL, NULL) != 0);
    CHECK(take(NULL, NULL, &taken, NULL, NULL) != 0);
    CHECK(count_records(ORMA_EV_RMW_CALL) == (on ? 2u : 0u));
  }
  __atomic_store_n(&header->options, 0, __ATOMIC_RELAXED);
  const orma_record * r = last_record(slot_of((uint32_t)gettid()), ORMA_EV_RMW_CALL);
  orma_ev_rmw_call c;
  memcpy(&c, r + 1, sizeof c);
  CHECK(c.handle == 0 && c.op == ORMA_RMW_CALL_TAKE && c.ret != 0 && c.duration_ns > 0);
}

typedef void (*reader_fn)(
  uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
typedef void (*reader26_fn)(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
typedef void (*history_fn)(uintptr_t, uintptr_t, uintptr_t, uintptr_t);
typedef void (*history3_fn)(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);

// Fast DDS 2's and 3's reader constructors are recorded with the option off, as init events; its
// losses only with it on. The stub is check_dds's, loaded global.
static void check_loss(void)
{
  const char * (*stub_last)(void) = (const char * (*)(void))dlsym(RTLD_DEFAULT, "stub_last");
  reader_fn reader = (reader_fn)dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
    "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS_"
    "8fastrtps4"
    "rtps12IPayloadPoolEE");
  reader26_fn reader26 = (reader26_fn)dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
    "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerE");
  history_fn history = (history_fn)dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC1ERKNS1_11TypeSupportERKNS1_"
    "16TopicDescriptionERKNS1_13DataReaderQosE");
  uintptr_t (*update)(uintptr_t, int32_t) = (uintptr_t(*)(uintptr_t, int32_t))dlsym(
    RTLD_DEFAULT, "_ZN8eprosima7fastdds3dds14DataReaderImpl25update_sample_lost_statusEi");
  uintptr_t (*remove)(uintptr_t, uintptr_t) = (uintptr_t(*)(uintptr_t, uintptr_t))dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS_8fastrtps4rtps13"
    "CacheChange_tE");
  reader_fn reader3 = (reader_fn)dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds14DataReaderImplC1EPNS1_14SubscriberImplERKNS1_11TypeSupportEPNS1_"
    "16TopicDescriptionERKNS1_13DataReaderQosEPNS1_18DataReaderListenerESt10shared_ptrINS0_4"
    "rtps12IPayloadPoolEE");
  history3_fn history3 = (history3_fn)dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds6detail17DataReaderHistoryC1ERKNS1_11TypeSupportERKSt10shared_ptr"
    "INS1_13TopicDataType7ContextEERKNS1_16TopicDescriptionERKNS1_13DataReaderQosE");
  uintptr_t (*remove3)(uintptr_t, uintptr_t) = (uintptr_t(*)(uintptr_t, uintptr_t))dlsym(
    RTLD_DEFAULT,
    "_ZN8eprosima7fastdds3dds6detail17DataReaderHistory17remove_change_subEPNS0_4rtps13"
    "CacheChange_tE");
  CHECK(ours((void *)reader3, NULL) && ours((void *)history3, NULL) && ours((void *)remove3, NULL));
  CHECK(ours((void *)reader, NULL) && ours((void *)reader26, NULL) && ours((void *)history, NULL));
  CHECK(ours((void *)update, NULL) && ours((void *)remove, NULL));
  reader26(0xA200, 1, 2, 3, 4, 0x5005);
  CHECK(strstr(stub_last(), "DataReaderListenerE") != NULL);
  reader(0xA000, 1, 2, 3, 4, 5, 0x7007);
  CHECK(strstr(stub_last(), "IPayloadPoolEE") != NULL);
  history(0xA100, 1, 2, 3);
  reader3(0xA300, 1, 2, 3, 4, 5, 0x7007);
  CHECK(strstr(stub_last(), "INS0_4rtps12IPayloadPoolEE") != NULL);
  history3(0xA400, 1, 2, 3, 4);
  CHECK(strstr(stub_last(), "7ContextEE") != NULL);
  CHECK(count_records(ORMA_EV_DDS_READER) == 5);
  for (int on = 0; on < 2; on++) {
    __atomic_store_n(&header->options, on ? ORMA_OPTION_LOSS : 0, __ATOMIC_RELAXED);
    CHECK(update(0xA000, 3) == 0xA003 && update(0xA000, 0) == 0xA000);
    CHECK(remove(0xA100, 0x1) == 1 && strstr(stub_last(), "remove_change_sub") != NULL);
    CHECK(remove3(0xA400, 0x1) == 1 && strstr(stub_last(), "EPNS0_4rtps13Cache") != NULL);
    CHECK(count_records(ORMA_EV_DDS_LOSS) == (on ? 3u : 0u));
  }
  __atomic_store_n(&header->options, 0, __ATOMIC_RELAXED);
  const orma_thread_slot * s = slot_of((uint32_t)gettid());
  CHECK(records(s, ORMA_EV_DDS_READER, 0xA000) == 1 && records(s, ORMA_EV_DDS_READER, 0xA100) == 1);
  CHECK(records(s, ORMA_EV_DDS_READER, 0xA200) == 1);
  CHECK(records(s, ORMA_EV_DDS_READER, 0xA300) == 1 && records(s, ORMA_EV_DDS_READER, 0xA400) == 1);
  orma_ev_dds_loss l;
  memcpy(&l, last_record(s, ORMA_EV_DDS_LOSS) + 1, sizeof l);
  CHECK(l.object == 0xA400 && l.kind == ORMA_DDS_HISTORY && l.count == 1);
  CHECK(records(s, ORMA_EV_DDS_LOSS, 0xA000) == 1 && records(s, ORMA_EV_DDS_LOSS, 0xA100) == 1);
}

typedef int (*proxy_writer_fn)(
  uintptr_t, uintptr_t, uintptr_t, uintptr_t, const uintptr_t *, uintptr_t, uintptr_t, int64_t,
  int64_t);
typedef int32_t (*new_reader_fn)(
  uintptr_t, uintptr_t, uintptr_t, uintptr_t, const char *, uintptr_t, uintptr_t, uintptr_t,
  uintptr_t, uintptr_t);

struct endpoint_find
{
  uint64_t object;
  char got[64];
};

static void endpoint_one(const orma_record * r, void * arg)
{
  struct endpoint_find * f = arg;
  orma_ev_dds_endpoint e;
  memcpy(&e, r + 1, sizeof e);
  if (r->event == ORMA_EV_DDS_ENDPOINT && e.object == f->object) {
    snprintf(f->got, sizeof f->got, "%u %s", e.kind, (const char *)(r + 1) + sizeof e);
  }
}

// The kind and topic of the endpoint event of `object`.
static const char * endpoint_of(const orma_thread_slot * s, uint64_t object)
{
  static struct endpoint_find f;
  f = (struct endpoint_find){.object = object};
  each_record(s, endpoint_one, &f);
  return f.got;
}

// Cyclone's reader and proxy writer defragmenters are recorded with the option off, as init events,
// with their topics and the defragmenter's reliability; the completed samples only with it on. The
// defragmenter made outside a proxy writer (the domain's own) is not recorded.
static void check_cyclone_loss(void)
{
  const char * (*stub_last)(void) = (const char * (*)(void))dlsym(RTLD_DEFAULT, "stub_last");
  new_reader_fn reader = (new_reader_fn)dlsym(RTLD_DEFAULT, "ddsi_new_reader");
  proxy_writer_fn writer = (proxy_writer_fn)dlsym(RTLD_DEFAULT, "ddsi_new_proxy_writer");
  void * (*defrag_new)(uintptr_t, int, uint32_t) =
    (void * (*)(uintptr_t, int, uint32_t))dlsym(RTLD_DEFAULT, "nn_defrag_new");
  void * (*rsample)(void *, void *, const int64_t *) =
    (void * (*)(void *, void *, const int64_t *))dlsym(RTLD_DEFAULT, "nn_defrag_rsample");
  CHECK(ours((void *)reader, NULL) && ours((void *)writer, NULL));
  CHECK(ours((void *)defrag_new, NULL) && ours((void *)rsample, NULL));
  CHECK(reader(1, 2, 3, 4, "rt/chatter", 6, 7, 8, 9, 0x10) == 0);
  CHECK(strcmp(stub_last(), "ddsi_new_reader") == 0);
  CHECK(defrag_new(0, 0, 4) == (void *)0xD000);
  static const char topic[] = "rt/big";
  const uintptr_t plist[5] = {0, 0, 0, 0, (uintptr_t)topic};
  CHECK(writer(1, 2, 3, 4, plist, 6, 7, 7, 9) == 0 && writer(1, 2, 3, 4, plist, 6, 7, 8, 9) == 0);
  CHECK(count_records(ORMA_EV_DDS_ENDPOINT) == 3);
  const orma_thread_slot * s = slot_of((uint32_t)gettid());
  CHECK(strcmp(endpoint_of(s, 0), "2 rt/chatter") == 0);
  CHECK(strcmp(endpoint_of(s, 0xD000), "3 rt/big") == 0);
  CHECK(strcmp(endpoint_of(s, 0xD001), "4 rt/big") == 0);
  int rdata;
  for (int on = 0; on < 2; on++) {
    __atomic_store_n(&header->options, on ? ORMA_OPTION_LOSS : 0, __ATOMIC_RELAXED);
    for (int64_t seq = 4; seq < 8; seq++) {
      CHECK(rsample((void *)0xD000, &rdata, &seq) == ((seq & 1) ? &rdata : NULL));
    }
    CHECK(count_records(ORMA_EV_DDS_SAMPLE) == (on ? 2u : 0u));
  }
  __atomic_store_n(&header->options, 0, __ATOMIC_RELAXED);
  orma_ev_dds_sample d;
  memcpy(&d, last_record(s, ORMA_EV_DDS_SAMPLE) + 1, sizeof d);
  CHECK(d.object == 0xD000 && d.seq == 7);
}

// A Cyclone 11 proxy writer keeps its arguments in their places and records nothing; the points
// orma cannot count at are marked missing (design 20.16.1).
static void check_cyclone11(const char * stub)
{
  CHECK(dlopen(stub, RTLD_NOW | RTLD_GLOBAL) != NULL);
  typedef int32_t (*new_fn)(
    uintptr_t *, uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t,
    int64_t, uint64_t);
  new_fn writer = (new_fn)dlsym(RTLD_DEFAULT, "ddsi_new_proxy_writer");
  CHECK(ours((void *)writer, NULL));
  uintptr_t out = 0;
  CHECK(writer(&out, 1, 2, 3, 4, 5, 6, 7, 8, 9) == 0 && out == 0xD000);
  CHECK(count_records(ORMA_EV_DDS_ENDPOINT) == 0);
  const uint64_t want = (uint64_t)1 << (ORMA_EV_DDS_ENDPOINT % 64) | (uint64_t)1
                                                                       << (ORMA_EV_DDS_SAMPLE % 64);
  CHECK(header->missing[ORMA_EV_DDS_ENDPOINT / 64] == want);
  header->missing[ORMA_EV_DDS_ENDPOINT / 64] = 0;
}

// Spans need no option; the key of an end is the address its begin named.
static void check_spans(void)
{
  static const char outer[] = "outer";
  static const char inner[] = "inner";
  for (int i = 0; i < 3; i++) {
    orma_span_begin(outer);
    orma_span_begin(inner);
    orma_span_end(inner);
    orma_span_end(outer);
  }
  const orma_thread_slot * s = slot_of((uint32_t)gettid());
  CHECK(records(s, ORMA_EV_SPAN_BEGIN, (uintptr_t)outer) == 3);
  CHECK(records(s, ORMA_EV_SPAN_BEGIN, (uintptr_t)inner) == 3);
  CHECK(records(s, ORMA_EV_SPAN_END, (uintptr_t)outer) == 3);
  CHECK(records(s, ORMA_EV_SPAN_END, (uintptr_t)inner) == 3);
  CHECK(strcmp(span_name(last_record(s, ORMA_EV_SPAN_BEGIN)), "inner") == 0);
}

static uint64_t word(const orma_record * r, int i)
{
  uint64_t w;
  memcpy(&w, (const uint8_t *)(r + 1) + sizeof w * (size_t)i, sizeof w);
  return w;
}

// The delivery points (docs/instrumentation.md 2.13): one record each with the arguments, and the
// call passed on. The loan calls reach librcl, which refuses the null endpoint.
static void check_delivery(const char * stub)
{
  void * lib = dlopen(stub, RTLD_NOW | RTLD_GLOBAL);
  CHECK(lib != NULL);
  const char * (*stub_last)(void) = (const char * (*)(void))dlsym(lib, "stub_last");
  static const uint64_t data[2] = {0x123456789, 0};
  void (*ipc_publish)(const void *, const void *, int64_t, size_t) = (void (*)(
    const void *, const void *, int64_t, size_t))dlsym(RTLD_DEFAULT, "rcl_ipc_trace_publish");
  void (*ipc_take)(const void *, const void *, const void *, int64_t, bool) =
    (void (*)(const void *, const void *, const void *, int64_t, bool))dlsym(
      RTLD_DEFAULT, "rcl_ipc_trace_take");
  void (*ipc_release)(const void *) =
    (void (*)(const void *))dlsym(RTLD_DEFAULT, "rcl_ipc_trace_release");
  int8_t (*shm)(void *, void *) =
    (int8_t(*)(void *, void *))dlsym(RTLD_DEFAULT, "z_bytes_from_shm_mut");
  void (*py_take)(const void *, const void *) =
    (void (*)(const void *, const void *))dlsym(RTLD_DEFAULT, "rclpy_trace_take_converted");
  void (*py_publish)(const void *) =
    (void (*)(const void *))dlsym(RTLD_DEFAULT, "rclpy_trace_publish_enter");
  int32_t (*borrow)(const void *, const void *, void **) = (int32_t(*)(
    const void *, const void *, void **))dlsym(RTLD_DEFAULT, "rcl_borrow_loaned_message");
  int32_t (*loan_publish)(const void *, void *, void *) =
    (int32_t(*)(const void *, void *, void *))dlsym(RTLD_DEFAULT, "rcl_publish_loaned_message");
  CHECK(ours((void *)ipc_publish, "rcl_ipc_trace_publish") && ours((void *)ipc_take, NULL));
  CHECK(ours((void *)ipc_release, NULL) && ours((void *)shm, NULL));
  CHECK(ours((void *)py_take, NULL) && ours((void *)py_publish, NULL));
  CHECK(ours((void *)borrow, NULL) && ours((void *)loan_publish, NULL));

  ipc_publish(K(0x10), K(0x20), 77, 2);
  CHECK(strcmp(stub_last(), "rcl_ipc_trace_publish") == 0);
  ipc_take(K(0x30), K(0x40), data, 77, true);
  CHECK(strcmp(stub_last(), "rcl_ipc_trace_take") == 0);
  ipc_release(K(0x40));
  CHECK(strcmp(stub_last(), "rcl_ipc_trace_release") == 0);
  CHECK(
    shm((void *)(uintptr_t)0x50, NULL) == 0 && strcmp(stub_last(), "z_bytes_from_shm_mut") == 0);
  py_publish(K(0x60));
  CHECK(strcmp(stub_last(), "rclpy_trace_publish_enter") == 0);
  py_take(K(0x70), K(0x80));
  CHECK(strcmp(stub_last(), "rclpy_trace_take_converted") == 0);
  void * loan = (void *)(uintptr_t)0x1;
  CHECK(borrow(NULL, NULL, &loan) != 0 && loan_publish(NULL, NULL, NULL) != 0);

  const orma_thread_slot * s = slot_of((uint32_t)gettid());
  const orma_record * r = last_record(s, ORMA_EV_RCL_IPC_PUBLISH);
  CHECK(word(r, 0) == 0x10 && word(r, 1) == 0x20 && word(r, 2) == 77 && word(r, 3) == 2);
  r = last_record(s, ORMA_EV_RCL_IPC_TAKE);
  CHECK(word(r, 0) == 0x30 && word(r, 1) == 0x40 && word(r, 2) == (uintptr_t)data);
  CHECK(word(r, 3) == 77 && word(r, 4) == data[0] && word(r, 5) == 1);
  CHECK(word(last_record(s, ORMA_EV_RCL_IPC_RELEASE), 0) == 0x40);
  CHECK(word(last_record(s, ORMA_EV_ZENOH_SHM_PAYLOAD), 0) == 0x50);
  CHECK(word(last_record(s, ORMA_EV_RCLPY_PUBLISH_ENTER), 0) == 0x60);
  r = last_record(s, ORMA_EV_RCLPY_TAKE_CONVERTED);
  CHECK(word(r, 0) == 0x70 && word(r, 1) == 0x80);
  // A refused borrow names no loan.
  r = last_record(s, ORMA_EV_RCL_LOAN_BORROW);
  CHECK(word(r, 0) == 0 && word(r, 1) == 0 && (int32_t)word(r, 2) != 0);
  CHECK(count_records(ORMA_EV_RCL_LOAN_PUBLISH) == 1);
}

static void check_collect(const char * cuda_stub, const char * dds_stub, const char * delivery_stub)
{
  // dlsym forwards RTLD_NEXT as a tail call, so it still means after this program.
  CHECK(ours(dlsym(RTLD_NEXT, "rcl_wait"), "rcl_wait"));
  check_spans();
  check_cuda(cuda_stub);
  check_dds(dds_stub);
  check_delivery(delivery_stub);
  check_rmw();
  check_loss();
  check_cyclone_loss();
}

int main(int argc, char ** argv)
{
  if (argc == 2 && strcmp(argv[1], "nofile") == 0) {
    check_nofile();
    printf("ok\n");
    return 0;
  }
  ros_trace_rcl_init(NULL);
  ros_trace_rcl_publish(K(0x1), NULL);
  open_own_file();
  // Before arming, init events reach the ring and the others do not.
  const orma_thread_slot * own = slot_of((uint32_t)gettid());
  CHECK(records(own, ORMA_EV_RCL_INIT, 0) == 1 && records(own, ORMA_EV_RCL_PUBLISH, 0) == 0);
  __atomic_store_n(&header->armed, 1, __ATOMIC_RELAXED);
  if (argc == 5 && strcmp(argv[1], "collect") == 0) {
    check_collect(argv[2], argv[3], argv[4]);
  } else if (argc == 3 && strcmp(argv[1], "cyclone11") == 0) {
    check_cyclone11(argv[2]);
  } else if (argc == 3 && strcmp(argv[1], "rclcpp-local") == 0) {
    check_rclcpp_local(argv[2]);
  } else if (argc == 3) {
    check_flux(argv[1], argv[2]);
  } else {
    asan = argc == 2 && strcmp(argv[1], "asan") == 0;
    check_workers();
    check_fields();
    run(nest_deep);
    run(many_keys);
    run(flood);
    check_slots();
    check_fork();
  }
  for (int w = 0; w < ORMA_MISSING_WORDS; w++) {
    CHECK(header->missing[w] == 0);
  }
  printf("ok\n");
  return 0;
}
