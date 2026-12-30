# 사용법

설치는 [install.md](install.md), 문제 해결은 [troubleshooting.md](troubleshooting.md)에 있다. 모든 명령은 워크스페이스를 source한 셸에서 실행한다.

## 1. 상태 확인

```bash
orma status
orma check
```

`orma status`의 둘째 줄이 수집원의 상태다.

```text
orma-collectd: orma-collectd 0.0.0, /run/user/2002/orma/collectd.sock
ormad: connected, lttng: available, preload processes: 0
monitor: idle, window 1s, selection all, sched
recordings: none
executor probes: 4021 (camera_node) stock, 4107 (python3) rcl_executor
delivery probes: 4021 (camera_node) loan+zenoh_shm, 4107 (python3) broker+loan+zenoh_shm+rclpy
```

| 값 | 뜻 |
| --- | --- |
| `ormad: connected` | uprobe, sched, eBPF 비용 사용 가능 |
| `ormad: absent` | ormad가 실행되지 않아 `preload`, `lttng`만 동작한다 |
| `ormad: denied` | 사용자가 그룹 `orma`에 없다. 다시 로그인한다([install.md](install.md) 2절) |
| `ormad: lost` | 연결이 끊겼다. 재연결 시 같은 요청을 다시 보낸다 |
| `lttng: absent` | PATH에 `lttng`가 없다 |
| `preload processes` | `preload`나 `lttng` 방식으로 실행한 프로세스 수 |
| `executor probes` | ROS 프로세스마다 executor에 부착된 uprobe(아래) |
| `delivery probes` | ROS 프로세스마다 부착된 전달 경로 probe: `broker`, `loan`, `zenoh_shm`, `rclpy`([instrumentation.md](instrumentation.md) 2.13) |

`executor probes`의 값:

- `stock`: `rcl_wait`와 rclcpp executor tracepoint
- `rcl_executor`: `stock`에 `rcl_executor` core의 anchor를 추가한 것([instrumentation.md](instrumentation.md) 2.12)

`orma check`:

- 이 장비에서 orma의 가정이 맞는지 검사한다(기본 10 s, `--duration S`).
- 일부 항목은 검사 중에 노드를 새로 실행해야 나온다.
- 행마다 `pass`, `fail`, `unknown` 중 하나가 나오고, `fail`이 하나라도 있으면 exit code는 1이다.
- `unknown`은 판단할 근거가 부족하다는 뜻이고, 이유를 옆에 출력한다.
- 행마다의 뜻은 [troubleshooting.md](troubleshooting.md)의 `orma check` 항목에 있다. ormad가 없으면 `ormad`, `lttng`, `intercept`, `container pid N (preload)` 행만 나온다.

`orma check DIR`:

- 기록의 값끼리 맞는지 창마다 검사한다. orma-collectd 없이 돈다.
- 규칙: 구독 콜백이 돌았는데 받은 것이 0, 콜백이 받은 것보다 많음, 받은 것이 발행보다 많음(`--all`과 `uprobe`로 기록했을 때만), 관측 process의 CPU 합이 host보다 큼, thread의 CPU 합이 process보다 큼, `sched` node의 CPU 합이 process보다 큼, 개수, rate, 크기, 시간이 0보다 작음, 퍼센트가 한계보다 큼, 창 하나가 기록의 보통 창보다 3배 넘게 김.
- 어긋난 창마다 창 끝 시각, 규칙, entity, 두 값을 찍는다. 하나라도 있으면 exit code는 1이다. 보고서 맨 위에도 같은 결과가 나온다.
- 같은 process의 intra-process 전달, `wall_bound` node의 CPU(콜백의 벽시계 시간)는 검사하지 않는다.

## 2. 방식 선택

세 방식은 같은 함수를 보고 같은 형식으로 낸다. 부착 방법과 비용이 다르고, 한 방식에만 있는 값은 [instrumentation.md](instrumentation.md) 8절에 있다.

| 방식 | 부착 시점 | 관측 대상 비용(1 kHz C++ chain, p99) | 용도 |
| --- | --- | --- | --- |
| `preload` | 프로세스 시작 시 `LD_PRELOAD` | +0-5 us | 실시간 시스템의 기본 |
| `lttng` | 프로세스 시작 시 `LD_PRELOAD`. 세션은 orma-collectd가 관리한다 | +10-22 us, 코어의 7-11% | ros2_tracing 도구로 읽을 CTF가 필요한 경우 |
| `uprobe` | 실행 중인 프로세스에 즉시 | +30-80 us, 코어의 14-30% | 재시작 불가능한 프로세스를 잠깐 보는 경우 |

- 비용은 Orin, 6.8 RT kernel에서 잰 값이다. 측정 조건은 [README](../README.md)의 실시간 영향 절에 있다.
- uprobe는 같은 함수를 호출하는 스레드끼리 커널 안에서 직렬화한다. 1 kHz 이상의 RT 부하에는 `preload`를 사용한다.
- uprobe는 probe 하나의 부착에 약 0.25 s, 해제에 약 1.1 s가 걸린다. 대상을 고른 뒤 첫 값이 나오기까지 수 초가 걸린다.
- 콜백 안 CPU와 scheduling latency(`sched`)를 재려면 방식과 관계없이 ormad가 필요하다.
- malloc attribution은 `preload`에서만 동작한다.

선택 수집은 활성화해야 동작한다.

| 수집 | 활성화 옵션 | `preload` | `lttng` | `uprobe` | 나오는 곳 |
| --- | --- | --- | --- | --- | --- |
| CUDA driver API 호출 | `--gpu` | O | O | O | `orma node cb`의 CUDA 열, `orma node cuda`, rqt의 GPU tab |
| DDS write 호출 | `--dds` | O | O | O | `orma topic delay`의 DDS 열 |
| rmw publish와 take 호출 | `--rmw` | O | O | O | `orma topic delay`의 `rmw calls` 표 |
| 수신 손실(건너뛴 발행 번호, 전송 중 손실, history에서 밀려남) | `--loss` | O | O | O(Cyclone DDS의 `seq_lost` 제외) | `orma topic loss --loss`, rqt Subscriptions tab의 `seq lost`, `DDS lost`, `evicted` 열 |
| futex 대기 | `--futex` | ormad | ormad | ormad | `orma node cb`의 futex 열, rqt의 Threads tab |
| span(`liborma_span`) | 항상 | O | O | O | `orma span`(8절) |
| 장비 상태(CPU 사용률, 메모리, 디스크, clock, 온도, 네트워크, GPU, Jetson의 메모리 버스) | 항상 | 방식과 무관 | 방식과 무관 | 방식과 무관 | `orma top` |

- futex 대기는 방식과 관계없이 ormad가 커널 tracepoint로 잰다. ormad가 없으면 열이 `-`로 나온다.
- `--loss`는 구독이 받지 못한 샘플을 두 단계로 나눈다. `transport_lost`는 DDS가 받기 전에 잃은 샘플이다(SHM segment나 port가 넘침, UDP 손실, 조각 일부를 잃은 큰 메시지). `history_evicted`는 받았지만 take가 늦어 구독의 history depth를 넘어 밀려난 샘플이다. 수집 지점과 한계는 [instrumentation.md](instrumentation.md) 5.6에 있다.
  - Fast DDS 2.x와 3.x는 두 값을 모두 센다. Cyclone DDS 0.10은 `transport_lost`만 세고, 11은 둘 다 세지 못한다. `history_evicted`는 `-`이고, 발행 수 - take 수 - `transport_lost`가 그 값에 가깝다. rmw_zenoh는 두 값 모두 `-`다.
  - 메시지가 발행 process의 Fast DDS SHM segment(기본 512 KiB)보다 크면 표 아래에 `warning:` 줄이 나온다. 이런 메시지는 조각이 서로를 밀어내 best effort 구독에서 잃기 쉽다. Fast DDS의 XML profile에서 `segment_size`를 늘린다. 메시지 크기가 있어야 판단하므로 `--bandwidth`를 켠 uprobe 방식에서만 나온다.
  - `seq_lost`는 두 단계를 합쳐 건너뛴 발행 번호로 센다. Fast DDS와 rmw_zenoh는 rmw가 준 번호로, Cyclone DDS 0.10과 11은 shim이 받은 샘플에서 읽은 writer의 번호로 센다. Cyclone DDS의 번호는 `preload`, `lttng` 방식에서만 나오고, `uprobe` 방식에서는 `-`이며 `probes_missing`에 `cyclone_writer_seq`가 나온다. Cyclone DDS의 같은 프로세스 안 전달은 번호가 없다. 값이 있으면 `lost`도 이 값이다.
  - `lost by`(`lost_by`)는 `lost`를 센 방법이다. `skipped numbers`는 `seq_lost`, `not taken in 5 s`는 발행 뒤 5 s 안에 take되지 않은 발행이다(발행보다 5 s 늦은 window에 들어가고, 기록 끝 5 s의 발행은 세지 않는다). `published - taken`은 rcl ABI 프로세스(지원하지 않는 Humble)의 window 안 발행 수 - take 수이고 window 경계에서 틀린다. `flux drops`는 flux가 버린 수다.
  - UDP 수신 버퍼가 넘쳤는지는 `orma top`의 `rcvbuf errors`(`/proc/net/snmp`)로도 본다. 호스트 전체의 값이라 구독별로 나뉘지 않는다.
- CUDA 열은 `libcuda.so.1` 호출에 걸린 시간이고, GPU 안의 kernel 실행 시간은 재지 않는다. 비동기 launch는 즉시 반환하므로, 기다린 시간은 sync 열과 동기 copy에 나타난다.

## 3. preload, lttng 방식으로 실행

```bash
orma run -- ros2 run demo_nodes_cpp talker               # preload (default)
orma run --method lttng -- ros2 launch my_pkg my.launch.py
eval "$(orma env)"                                       # into this shell
```

`orma run`과 `orma env`가 설정하는 환경 변수:

| 변수 | 값 |
| --- | --- |
| `LD_PRELOAD` | `liborma_preload.so` 또는 `liborma_lttng.so`. 기존 값은 그 뒤에 유지된다 |
| `PYTHONPATH` | rclpy가 호출하지 않는 trace 함수를 대신 호출하는 `orma_rclpy`를 자동으로 로드한다 |
| `LTTNG_HOME` | `lttng` 전용. `$XDG_RUNTIME_DIR/orma/lttng`(orma-collectd의 session daemon 위치) |

launch 파일에서는 `OrmaTrace`를 노드보다 앞에 넣는다. 그 뒤에 실행되는 프로세스만 환경 변수를 받는다.

```python
from orma_cli.launch import OrmaTrace
from launch import LaunchDescription
from launch_ros.actions import Node


def generate_launch_description():
    return LaunchDescription([
        OrmaTrace(method="preload", record=True, max_duration_s=600),
        Node(package="demo_nodes_cpp", executable="talker"),
    ])
```

| 인자 | 뜻 |
| --- | --- |
| `method` | `preload`(기본), `lttng`, `uprobe`. `uprobe`는 환경 변수 없이 기록만 시작한다 |
| `record` | 참이면 launch 시작 시 기록을 시작한다. 기본값은 거짓 |
| `stop_on_shutdown` | 참(기본)이면 launch 종료 시 기록을 멈추고, 거짓이면 기록이 한도까지 계속된다 |

그 밖의 인자는 5절 기록 옵션의 필드 이름이다: `node`, `topic`, `exclude`(대상, 이름 전체에 맞는 정규식), `kind`, `dir`, `name`, `max_duration_s`, `max_bytes`, `split_bytes`, `split_duration_s`, `cache_bytes`, `compression`, `bandwidth`, `sched`, `malloc`, `pss`, `gpu`, `dds`, `rmw`, `futex`, `loss`, `chains`, `latest_nodes`. `chains`는 `{"name": ..., "topics": [...], "mode": "lineage"}`의 목록이고, 항목에 `deadline`(7절의 조기 deadline miss 탐지)을 넣을 수 있다.

## 4. 모니터링

`ros2 node`, `ros2 topic`처럼 대상을 이름으로 지정한다. 실시간 명령은 window(기본 1 s)마다 표를 출력하고 Ctrl-C로 종료된다.

```bash
orma top                              # the machine: CPU clocks and use, memory, disks, memory bus, temperatures, network, GPUs, engines
orma node list
orma node info NODE                   # pid, RSS, topics and callbacks (once)
orma node cpu [NODE...]               # CPU%, busy%, callback Hz, RSS
orma node cb NODE [CB] [--gpu] [--futex]
orma node cuda [NODE...]              # CUDA driver calls, copies by memory, pinned memory
orma node sub NODE [TOPIC]
orma span [NAME...]
orma topic list|info|hz|bw|delay|path ...  # see orma topic below
```

명령별 열:

- `orma top`: CPU clock(최소, 평균, 최대 MHz와 CPU 수), 메모리 버스(EMC) 사용률과 clock(Jetson), 호스트 전체 CPU 사용률(CPU 1개 기준 %와 최대값), `cpu by process` 줄(관측한 프로세스 합, 이름이 붙은 다른 프로세스 합, 나머지 프로세스 수와 합, 어느 프로세스에도 들지 않은 CPU. 값이 없는 부분은 `-`이고 0으로 세지 않는다), 메모리 사용량과 swap과 `Shmem`, `/dev/shm` 줄(파일 수, 크기, 할당 크기)과 `shm` 표(소유자마다 파일 수, 크기, 할당 크기, segment 수, 가장 작은 segment와 가장 큰 segment), `disks` 표(디스크마다 초당 읽기와 쓰기 bytes), `other processes` 표(관측하지 않은 프로세스 중 CPU가 가장 많은 8개와 RSS가 가장 큰 8개의 pid, `comm`, CPU, RSS, 그리고 나머지의 수와 합. command line은 읽지 않는다), thermal zone 온도, throttle counter 증가분(x86), interface별 rx와 tx의 초당 bytes, 초당 패킷 수, drop, error, UDP error counter 증가분, `gpus` 표(번호, 이름, 사용률, 메모리(사용/전체), SM clock, 온도, 전력, clock 제한 이유), `engines` 표(Jetson의 VIC, NVENC, NVDEC, NVJPG, OFA마다 clock과 켜져 있던 비율), `power` 표(센서마다 W. x86의 RAPL zone은 ormad가 읽어 보내고, Jetson의 INA3221 채널은 라벨마다 나온다. 한 센서가 다른 센서를 포함하므로 더하지 않는다. 값이 없는 출처는 이유가 나온다)
- `orma node cpu`: 노드 이름, pid, CPU%, CPU source, busy%(wall time), 콜백 Hz, RSS, `restarted`(아래 "다시 시작한 프로세스").
  - RSS는 프로세스 단위 값이라, 한 프로세스에 노드가 여럿이면 `(shared)`로 표시한다.
  - 표 아래에 프로세스 경고(표 넘침, flux GPU wedged)가 나온다.
- `orma node cb`: 콜백, 노드, pid, Hz, expected Hz, 콜백 실행 시간 p50, p90, p99, max, dispatch latency p99.
  - `--gpu`면 `cuda api`(실행 한 번당 CUDA 호출 시간)와 `cuda sync`(그중 synchronize 시간), `--futex`면 `futex`(실행 한 번당 대기 시간) 열이 추가된다.
  - CB를 주면 이름에 CB가 들어간 콜백만 보인다.
- `orma node cuda`: `--gpu`를 활성화하고 두 표를 보인다. NODE를 주면 그 노드가 든 프로세스만 보인다.
  - `cuda`: 프로세스마다 pid, comm, 호출 Hz, launch Hz, copy 대역폭, 할당 Hz, 오류 수, GPU 메모리, synchronize 시간 p50, p90, p99, max, pinned(창 끝에 쥔 pinned 메모리), register Hz.
  - `copies`: (프로세스, 메모리 종류)마다 한 행. 종류(`pageable`, `pinned`, `device`, `unknown`), 호출 Hz, 대역폭, 동기 copy의 GB/s, 비동기 copy 호출이 돌아오기까지의 평균 시간. 종류는 [instrumentation.md](instrumentation.md) 5.2에 있다.
  - `--gpu` 전에 할당이나 등록을 한 프로세스가 있으면 표 아래에 그 pid가 나온다. 그 프로세스의 호스트 쪽 copy는 `unknown`이다.
- `orma node sub`: (토픽, 구독 노드)마다 한 행. 토픽, 노드, pid, take Hz, loss%, loss 수, loss 수를 센 방법(`lost by`, `orma topic loss`와 같다), wakeup latency p50, p90, p99, max, QoS. TOPIC을 주면 그 토픽만 보인다.
- `orma span`: span 이름, 감싼 span, 감싼 콜백, 노드, pid, Hz, 길이 p50, p90, p99, max. NAME을 주면 그 이름만 보인다(8절).

```bash
orma node cpu
orma node cb /talker
orma node cb /camera/driver 'sub(/image)'
orma node sub /listener /chatter
```

| 옵션 | 뜻 |
| --- | --- |
| `--pid PID` | orma보다 먼저 실행 중이던 프로세스를 고른다. ormad가 uprobe를 부착한다 |
| `--method M` | 한 번 주면 모든 pid에 적용하고, pid마다 주면 순서대로 짝짓는다 |
| `--window S` | window 길이(s). 기본 1 s |
| `--infra` | 숨긴 infrastructure 토픽과 service 표시 |

- 이름은 정규식이 아니라 문자열 그대로 비교한다. 노드 이름은 `ros2 node list`와 같은 `/ns/name` 형식이다.
- 노드를 지정하면 그 노드가 든 프로세스를 고른다. 비용은 프로세스 단위로 든다. 컨테이너 안의 노드 하나만 골라도 uprobe는 프로세스 전체에 부착된다.
- 노드를 지정하지 않는 명령(`node list`, `node cpu`, `span`)은 모든 프로세스를 보인다. `orma run`으로 실행하지 않은 프로세스에는 uprobe를 부착하므로, 그 프로세스마다 uprobe 비용이 발생한다.
  - 시작 시 `[info] select_all`을 출력하고, 보일 것이 없으면 window 줄 아래에 `none`이 나온다.
- orma보다 먼저 실행 중이던 프로세스는 orma가 노드 이름을 알지 못해 이름으로 고르기 불가능하다. `--pid`로 고르면 콜백이 실행된 뒤 수 초 안에 이름이 채워진다(아래 `unlinked`).
- 프로세스 단위 값(프로세스 CPU, PSS)은 CLI에 없고, rqt의 Processes tree와 기록(`orma export --metric processes`)에 있다.
  - PSS는 rqt의 `pss` 체크를 활성화하거나 `orma record --pss`로 기록하는 동안에만 5 s마다 `smaps_rollup`으로 읽는다.
  - 커널은 이 값의 계산 시 대상의 mmap_lock을 점유한 채 대상의 page table 전체를 훑는다. 그동안 대상의 페이지 폴트와 mmap은 기다린다.
- `--gpu`, `--futex`(`node cb`), `--dds`, `--rmw`(`topic delay`), `--loss`(`topic loss`)는 2절의 선택 수집을 활성화한다. 비활성화하려면 rqt의 Selection tab을 사용한다.
- 선택, window 길이, 선택 수집 설정은 orma-collectd에 하나씩만 있고, 다른 터미널이나 rqt도 같은 설정을 사용한다.
- 클라이언트가 하나도 없으면 orma-collectd는 hot probe를 해제한다.
- tab 완성은 워크스페이스를 source하면 활성화된다(bash, zsh, argcomplete).
  - 명령과 옵션 외에 노드, 토픽, 노드의 콜백과 구독 토픽, span 이름, 기록 id를 완성한다.
  - 이름은 orma-collectd의 다음 window에서 읽으므로 최대 window 길이만큼 걸린다. orma-collectd가 없으면 이름 후보가 나오지 않는다.

```text
callbacks
  callback       node       pid     Hz   expected  p50      p90      p99      max      dispatch p99
  sub(/chatter)  /listener  393740  1.0  -         69.1us   69.1us   69.1us   69.1us   88.4us
  timer Talker   /talker    393739  1.0  1.0       185.8us  185.8us  185.8us  185.8us  30.9us
```

콜백 이름:

| 형식 | 뜻 |
| --- | --- |
| `sub(/chatter)` | 구독 콜백. 괄호 안은 토픽 |
| `srv(/add)` | service 콜백 |
| `timer cb_fn` | timer 콜백. 괄호에 넣을 대상이 없어 콜백을 정의한 함수 이름을 쓴다(인자 목록, template 인자, namespace, lambda 표시 제외) |
| `timer Talker` | `Talker` class 생성자 안의 lambda. rclpy의 `Talker.__init__.<locals>.<lambda>`도 같다 |
| `timer Talker.on_timer` | rclpy method. Python의 `__qualname__` |
| `flux(/image)` | flux 채널 콜백 |
| `<timer 0xaaaacbc8a330>` | 함수 이름을 알아내지 못한 콜백. 숫자는 콜백 객체 주소 |
| `... #a7e448` | 한 노드 안에 같은 이름이 둘 이상인 콜백. 주소 끝 여섯 자리로 구분한다 |

`unlinked`:

- orma가 노드를 알지 못하는 콜백과 구독이다. 노드 열이 `unlinked`이고 표 맨 아래에 나온다.
- `unlinked (cold)`: orma가 늦게 부착되어 노드 생성을 보지 못한 경우다.
- uprobe로 보는 rclcpp 프로세스에서는 orma가 executor에서 노드를 읽어 보통 2-3 s 안에 채운다. 그동안 콜백마다 uprobe 하나(약 1.25 us)가 더 호출된다. 10 s 안에 찾지 못하면 포기한다.
- 채워지지 않는 것: rclpy 노드, `EventsExecutor`와 지원하지 않는 Humble의 `StaticSingleThreadedExecutor`, intra-process 전용 구독, timer만 있는 콜백 그룹의 timer. 늦게 부착된 service는 `srv`와 함수 이름만 보인다.
- 처음부터 보려면 `orma node cpu`나 rqt를 먼저 실행하고 노드를 실행한다. 클라이언트가 연결된 동안은 모든 프로세스에 init probe가 부착되어 있다.

표시 규칙:

- 숨기는 것: `/rosout`, `/parameter_events`, `ros_discovery_info`, rclcpp가 노드마다 만드는 parameter service(`get_parameters` 등)와 그 콜백. `--infra`를 주면 보인다.
- latency 열 순서: p50, p90, p99, max. window 값의 p99.9는 기록과 rqt에만 있다.
- `-`: 미측정. `0`: 측정값 0
- CPU source `sched`: ormad가 잰 on-CPU. `wall_bound`: sched 없이 콜백 wall time으로 낸 상한
- window 줄 끝의 `behind`: orma-collectd가 window 하나를 window 길이 안에 모으지 못했다는 뜻이다.

`orma status`의 `orma:` 줄은 orma 자체의 비용이다.

```text
orma: collectd cpu 1.0% rss 6.9MiB, ormad cpu 0.4% rss 22.5MiB, shm files 0 ring drops 0, probes missing 6, collect 1.7ms
```

`probes missing`은 부착되지 않은 수집 지점 수다. 그 함수가 없는 라이브러리의 지점도 센다. 그 아래 `probes missing` 표가 지점마다 pid, 방식, 지점, 이유를 보인다. `orma check`에도 나온다.

다시 시작한 프로세스:

- orma-collectd는 window에 나온 프로세스마다 처음 나온 window와 마지막으로 살아 있던 window를 기억한다. 끝난 프로세스는 최근 64개까지 기억하고, orma-collectd가 다시 시작하면 비운다.
- 지금 살아 있는 프로세스가 같은 `comm`과 같은 node 이름(node가 없으면 같은 `comm`)으로 앞서 끝난 프로세스의 자리를 이었으면 `restarted 1x, 12 s ago`(다시 시작한 횟수, 그 프로세스가 처음 나온 뒤의 시간)를 붙인다. 같은 이름의 프로세스가 동시에 산 적이 있으면 붙이지 않는다. 보고서가 한 줄로 합치는 규칙과 같다(6절).
- `orma node cpu`의 `restarted` 열, `orma node info`의 줄, `orma top` 끝의 줄, rqt Processes tree의 프로세스 이름에 나온다. 기억에서 버린 프로세스가 있으면 횟수에 `+`가 붙는다.

`preload` 프로세스의 표가 넘치면 `orma node cpu` 표 아래에 경고가 나온다.

```text
warning: pid 4021 (camera_node): 3 samples not aggregated (thread table full)
```

| 경고 | 뜻 |
| --- | --- |
| `threads not traced (thread slots full)` | 프로세스의 traced 스레드 256개 초과 |
| `samples not aggregated (thread table full)` | 한 스레드의 콜백 종류 63개 초과(malloc attribution 활성화 시 31개) |
| `callbacks not timed (nested deeper than 16)` | 콜백 중첩 16단 초과 |

flux GPU가 wedged인 프로세스에는 `CUresult`와 함께 경고 한 줄이 추가된다. 그 프로세스에서는 GPU 채널의 claim, loan, take가 실패하고, orma는 이를 토픽의 publish drop으로 센다.

`orma top`:

- orma-collectd가 window마다 커널 counter와 NVML(Jetson은 sysfs)에서 읽는다.
- Jetson은 devfreq에 GPU가 있는지로 판별한다. Jetson의 NVML은 GPU를 보여 주지만 모든 값을 미지원으로 답하므로 sysfs를 먼저 쓴다. 사용률과 clock은 devfreq, 온도는 `gpu-thermal` zone, 전력은 INA3221의 `VDD_GPU_SOC` 채널이다. AGX Orin에서는 이 채널이 GPU 밖의 칩도 함께 먹이므로 전력은 tegrastats의 `VDD_GPU_SOC`와 같은 값이다.
- 메모리 버스는 ormad가 window마다 읽는다. `/sys/kernel/debug/cactmon/mc_all`(EMC clock의 kHz 단위 활동량)을 EMC clock(`/sys/kernel/debug/bpmp/debug/clk/emc/rate`)으로 나눈 값이고, tegrastats의 `EMC_FREQ`와 같다. debugfs는 root만 읽으므로 orma-collectd는 읽지 못한다. 이 파일이 없는 기기나 ormad가 없을 때는 `memory bus: -`로 나온다.
- 메모리 버스 줄 끝의 `about N GB/s`는 사용률에 그 보드의 최대 대역폭(EMC clock x 2 x 버스 폭)을 곱한 어림값이다. 버스 폭은 device tree의 모듈 번호로 정한다(AGX Orin 256비트, Orin NX와 Orin Nano 8GB 128비트, Orin Nano 4GB 64비트). 그 밖의 보드에서는 나오지 않는다. 엔진별 대역폭은 하드웨어가 따로 세지 않아 나오지 않고, 이 합계에 섞여 있다.
- `engines` 표의 `powered%`는 엔진이 켜져 있던 시간의 비율이다(`/sys/class/devfreq/*/device/power/runtime_active_time`의 증가분). 엔진은 일을 마친 뒤에도 잠깐 켜져 있으므로 실제로 일한 비율보다 크다. 쓰였는지와 얼마나 자주 쓰였는지를 보는 값이다. 첫 window는 `-`다.
- CPU 사용률, 메모리, 디스크는 `/proc/stat`, `/proc/meminfo`, `/proc/diskstats`에서 읽는다. CPU 사용률은 CPU가 idle도 iowait도 아닌 시간의 비율이다. 디스크는 `/sys/block`의 장치이고 파티션, loop, ram, zram, eMMC의 boot 영역은 제외한다. 첫 window의 CPU와 디스크는 `-`다.
- `shmem`은 `/proc/meminfo`의 `Shmem`이다. tmpfs, `/dev/shm`, 프로세스끼리 공유하는 anonymous 메모리가 함께 들어간다.
- `/dev/shm`은 window마다 그 디렉터리의 파일을 `lstat`으로 읽는다. 크기는 파일 크기이고, 할당 크기는 실제로 잡힌 page(`st_blocks`)다. 만들어 두고 쓰지 않은 segment는 할당 크기가 작다. 4096개까지만 읽고, 그보다 많으면 `(first 4096 files only)`가 붙는다.
- `shm` 표의 소유자는 파일 이름으로 정한다. `fastdds`는 `fastrtps_`, `fastdds_`와 그 이름의 `sem.` semaphore, `flux`는 `flux.`, `orma`는 `orma.`, `iceoryx`는 `iceoryx`, `iox`로 시작하는 파일이고, 나머지는 `other`다. `segments`, `smallest`, `largest`는 데이터를 담는 파일만 센다. `fastdds`에서는 `fastrtps_<16진수 id>`, `fastdds_<16진수 id>` 파일이고 port, lock, semaphore 파일은 빠진다. Jazzy의 Fast DDS 2.14에서 기본 segment(512 KiB)는 관리 영역이 더해져 549408 B(`536.5KiB`)로 나왔다.
- NVML이나 GPU가 없으면 `gpus` 표만 비고 나머지는 그대로 나온다.
- `--json`을 주면 window 메시지 전체를 한 줄에 하나씩 출력한다. 필드는 `common/orma_proto/schema/v1.json`의 `window`에 있다.

### `orma topic`

```bash
orma topic list [--infra]
orma topic info TOPIC
orma topic hz TOPIC... [--window S]
orma topic bw TOPIC... [--window S]
orma topic delay TOPIC... [--window S] [--dds] [--rmw]
orma topic path TOPIC... [--window S]
orma topic loss TOPIC... [--window S] [--loss]
```

```text
window 381  1s
  topic   pub Hz  expected  drops
  /scan   10.0    10.0      0
  /none   -       -         -
```

| 명령 | 값 |
| --- | --- |
| `list` | 관측 중인 프로세스의 토픽 이름. window 하나를 받고 종료 |
| `info` | transport(`ros`, `flux`), 발행 노드, 구독 노드. window 하나를 받고 종료 |
| `hz` | 발행 Hz, expected Hz, publish drop 수 |
| `bw` | 초당 발행 bytes, 메시지 하나의 크기(`msg size`, 초당 bytes / 발행 Hz) |
| `delay` | transport latency(발행에서 take까지) p50, p90, p99, max. `--dds`면 열 둘 추가, `--rmw`면 표 하나 추가(아래) |
| `path` | 표 셋(아래) |
| `loss` | 구독마다 이 window의 발행 수(`published`), take 수(`taken`), take 수 / 발행 수(`taken %`), `lost`, 명령을 시작한 뒤의 take 수 / 발행 수(`since start %`, 괄호 안은 take 수와 발행 수)(아래). 이어서 DDS가 받기 전에 잃은 이 window의 `dds lost`(`transport_lost`), `evicted`(`history_evicted`), 두 단계를 합쳐 건너뛴 발행 번호로 센 `seq lost`(`seq_lost`)와 `since start %`와 같은 window의 합(`since start seq/dds/evicted`) 열이 있다. 이 셋은 `--loss`를 켜야 값이 있고, 아니면 `-`다. 끝의 두 열은 발행자들과 구독의 QoS다 |

`info`는 발행자와 구독마다 노드와 QoS(reliability, durability, history, depth)를 출력한다. rmw가 실제로 쓰는 값이다. `uprobe` 방식에서 ormad가 붙기 전에 만들어진 endpoint는 `-`다.

`delay --dds`가 추가하는 열:

- `pub to dds p99`: `rclcpp_publish`에서 DDS write 시작까지
- `dds write p99`: write 호출 시간

`delay --rmw`가 추가하는 `rmw calls` 표([instrumentation.md](instrumentation.md) 5.5):

- `publish` 행: 토픽마다 `rmw_publish` 호출 시간 p50, p90, p99, max
- `take` 행: 구독마다 메시지를 받은 `rmw_take_with_info` 호출 시간. 같은 토픽이라도 구독 프로세스마다(C++, Python) 다르다

`path`의 표([instrumentation.md](instrumentation.md) 2.13):

- `paths`: 전달 경로(`broker`, `loan`, `shm`, `net`, `unknown`)별 take Hz와 transport latency
- `publishers`: loan을 빌려서 발행까지(`loan hold p99`), rclpy 발행의 변환(`py convert p99`)
- `subscriptions`: 구독마다 받은 경로, loan take 수, take에서 콜백 시작까지 p50과 p99, rclpy 변환 p99, broker 메시지나 loan을 보유한 시간 p99

`loss`:

- 발행 수는 그 토픽의 관측하는 발행자 전부의 발행 수 합이다. 발행자가 여럿이면 모두 더한다. 관측하지 않는 발행자가 하나라도 있으면 그 토픽의 발행 Hz가 `-`이므로 `taken %`도 `-`다.
- 구독이 발행자와 연결되지 않은 window(`lost`가 `-`이고 take도 없는 window)는 세지 않는다. 늦게 시작한 구독은 연결된 window부터 센다. `since start %`는 연결이 이어진 window들의 첫 window를 빼고 센다. 첫 window에는 도중에 연결된 구독의 일부 시간만 들어가기 때문이다.
- take 수가 발행 수보다 window 경계 오차(2개와 2%)보다 많으면 `-`다. orma가 관측하지 않는 발행자(다른 호스트의 발행자, 고르지 않은 프로세스)가 그 구독에 보낸 경우다. 경계 오차 안에서 더 많으면 100%로 둔다.
- 이 비율은 받지 못한 메시지 전체다. DDS 전송 중 손실(Fast DDS SHM segment 덮어쓰기, UDP 수신 버퍼 넘침)과 구독의 history depth를 넘어 take 전에 밀려난 메시지가 함께 들어가고, 어느 단계에서 버려졌는지는 나누지 않는다. `--loss`를 켜면 Fast DDS 구독은 두 단계로, Cyclone DDS 0.10 구독은 전송 중 손실만 나눠 보인다.
- rcl ABI 프로세스(지원하지 않는 Humble)에서는 take가 없던 window의 `lost`가 `-`이므로 그 window를 세지 않는다. 그래서 받은 것이 하나도 없는 window가 있으면 비율이 실제보다 높게 나온다.

`orma topic`의 동작:

- orma는 `ros2 topic`과 달리 구독자를 만들어 받는 쪽에서 세지 않고, 발행자와 구독자 프로세스 안에서 잰다. 그래서 DDS 전송이 새로 생기지 않고, `hz`에 네트워크 손실이 섞이지 않는다. 받은 수는 `orma node sub`의 take Hz로 본다.
- `delay`는 `ros2 topic delay`와 달리 header stamp를 사용하지 않는다. 같은 메시지의 발행 시각과 take 시각의 차이다.
- 토픽 이름은 그대로 비교한다. 명령은 그 토픽의 발행자와 구독자 프로세스를 고르고, `list`는 모든 프로세스를 고른다.
- 관측하지 않는 발행자의 값은 `-`다. 첫 window는 window 도중에 대상을 골라서 `-`일 가능성이 있다.

## 5. 기록

```bash
orma record [--pid PID]... [--method M] [--kind events|windows] [options]
```

- foreground에서는 window마다 상태를 한 줄 출력하고, 기록 중에 나온 경고와 오류(이벤트 손실, 조기 deadline miss 등)도 출력한다. Ctrl-C를 누르면 기록을 멈추고, 마무리한 뒤 검증 표를 출력한다.
- 기록은 orma-collectd가 보유하므로, 터미널을 닫거나 클라이언트가 죽어도 기록은 한도까지 계속된다.
- `--no-follow`를 주면 시작한 뒤 즉시 반환한다.

| 옵션 | 뜻 | 기본 |
| --- | --- | --- |
| `--all`, `--pid PID`..., `--node RE`, `--topic RE`, `--exclude RE` | 대상 | `--all` |
| `--method auto\|uprobe\|preload\|lttng` | `auto`는 프로세스마다 `preload`, `lttng`, `uprobe` 순 | `auto` |
| `--kind events\|windows` | 이벤트 전부 또는 window snapshot만 | `events` |
| `-o DIR`, `--name NAME` | 기록 디렉터리를 만들 상위 디렉터리와 기록 디렉터리 이름 | `~/.local/share/orma/records`, `orma-<시작 시각, UTC>` |
| `--max-duration S` | 길이 한도 | events 3시간, windows 24시간 |
| `--max-size BYTES` | 크기 한도 | 100 GiB |
| `--split-size BYTES`, `--split-duration S` | 이벤트 파일 분할 | 1 GiB, 미분할 |
| `--cache BYTES` | write buffer | 16 MiB |
| `--compression none\|zstd` | 이벤트 파일 압축 | `none` |
| `--bandwidth` | DDS 직렬화 크기(uprobe) | 비활성화 |
| `--sched`, `--no-sched` | 콜백 안 CPU와 scheduling latency | ormad가 있으면 활성화 |
| `--malloc` | 콜백별 할당(`preload`) | 비활성화 |
| `--pss` | 프로세스별 PSS(4절, 5 s마다) | 비활성화 |
| `--gpu`, `--dds`, `--rmw`, `--futex`, `--loss` | 2절의 선택 수집 | 비활성화 |
| `--full` | 위의 선택 수집(`--bandwidth`부터 `--loss`까지)을 모두 활성화한다. `--no-sched`처럼 따로 끈 것은 꺼진 채로 둔다 | 비활성화 |
| `--chain NAME=T1,T2,...[:first]` | 잴 chain(7절, 여러 번 지정 가능, `meta.json`에 기록) | 없음 |
| `--chain-file FILE` | `orma deadline build`가 쓴 파일의 chain(deadline 포함, 7절) | 없음 |
| `--latest-node RE` | 최신 입력으로 잇는 노드(7절, 여러 번 지정 가능) | 없음 |

- `--full`은 이 호스트에서 동작하지 않는 수집도 켠다. 기록은 실패하지 않는다. ormad가 없으면 `sched`, `futex`, `bandwidth`의 값은 비어(`-`) 기록되고, `preload`가 아닌 프로세스의 `malloc`도 비어 기록된다. 이때 경고는 나오지 않고 `meta.json`의 `options`에는 켠 값(`true`)으로 남는다.
- 기록에는 한도가 늘 있다. 주지 않으면 위 표의 기본값이고, 0이나 무한은 받지 않는다. 길이의 상한은 `~/.config/orma/collectd.toml`의 `max_duration_s`다(기본 7일). 기본 길이도 이 상한을 넘지 않고, 기본 크기는 디스크 하한 위의 여유 공간을 넘지 않는다.
- 이벤트 기록은 `orma analyze`가 전부 메모리에 올린다. 필요한 메모리는 기록 디렉터리 크기의 약 3배이므로, 분석할 기록은 `--max-duration`으로 짧게 끝낸다.
- 디스크 여유 공간이 하한(기본 max(2 GiB, 파일 시스템의 5%), `disk_floor_bytes`) 아래로 내려가면 기록은 `disk_floor`로 종료된다. 시작 시 여유 공간이 하한 + 1 GiB보다 적으면 시작하지 않는다.
- 기록은 동시에 4개까지 실행 가능하다.
- `--node`, `--topic`, `--exclude`는 이름 전체에 맞는 정규식이고, rqt Selection tab의 같은 칸과 뜻이 같다. 기록 중에 새로 시작된 노드도 이름이 맞으면 들어가고, 한 번 들어간 프로세스는 끝까지 남는다.

```bash
orma record list                       # active and recent recordings
orma record stop <id>
orma record show <id or directory>     # verification table: events, loss, Hz, warnings, event lines
```

기록 디렉터리:

```text
orma-20261008-153012/
  meta.json          targets, method, options, attached libraries, loss, gaps, end reason
  windows.jsonl      one line per window
  event_lines.jsonl  the event lines sent during the recording, one per line
  lock               held while the recording runs
  events/000.ormaev  --kind events; 000.ormaev.zst with --compression zstd
  ctf/               --kind events with --method lttng, in place of events/
```

`meta.json`:

- `state: truncated`: 마무리 전에 orma-collectd가 죽은 기록이다. orma-collectd의 자식 프로세스 `orma-collectd --guard`가 그 즉시 개수를 다시 세어 복구한다. guard도 함께 죽었으면 orma-collectd의 다음 시작이나 `orma record show`가 복구한다.
- `orma_version`: 기록한 orma-collectd의 버전과 커밋이다. 예: `0.1.0+0123456789ab`. 커밋하지 않은 변경이 있는 소스로 빌드했으면 `.dirty`가 추가된다.
- `ros`: 관측한 ROS 프로세스마다 배포판, 사용한 rmw(`rmw_fastrtps_cpp` 등), 값을 얻는 라이브러리의 경로와 build id다.
- `probes_missing`: 부착되지 않은 수집 지점 목록이다. 빈 열이 "호출이 없었다"인지 "볼 수 없었다"인지 가리는 데 사용한다.
- `gaps`: ormad 연결이 끊긴 구간처럼 값이 빈 구간이다.
- `system_start`, `system_end`: 시작과 끝의 장비 상태.
  - 커널 버전과 설정(`HZ`, preempt), cmdline, clocksource, `clock_gettime` 한 번의 비용, scheduler와 sched_ext, 격리 CPU, cpufreq governor와 EPP, 비활성화한 idle state, THP, 취약점 완화, lockdown, 가상화, 시계 동기 상태, 대상 프로세스의 Seccomp와 `cpu.max`를 담는다.
  - root만 읽기 가능한 값(debugfs)은 제외된다.
  - 다른 장비나 다른 날의 값과 비교하기 전에 이 상태부터 맞춘다.
- `interference`: 기록 시작부터 끝까지 늘어난 커널 counter다. CPU별 interrupt(`LOC`, `RES`, `CAL`, `TLB`, device interrupt 합 `dev`)와 softirq, vmstat의 reclaim, compaction, major fault, TLB flush, PSI, steal, 기록이 끝날 때 살아 있던 대상 스레드별 minor fault와 major fault, 실행 시간과 대기 시간을 담는다.
- `realtime_steps`: 기록 중에 CLOCK_REALTIME이 점프한 시각이다. 그 근처의 `header.stamp` 나이와 timestamp matching은 신뢰하지 않는다.
- `probe_changes`: ormad가 probe를 부착하거나 해제한 구간이다. 그동안 커널이 코드를 고치고 TLB를 비우므로, 그 구간의 tail은 orma가 만든 것으로 본다.
- `probes_missing`의 `shm_reader`: 같은 사용자의 다른 orma-collectd(다른 `XDG_RUNTIME_DIR`)가 그 프로세스의 공유 메모리 파일을 읽고 있어, 이 기록에는 그 프로세스의 값이 없다. 한 사용자에 orma-collectd 하나를 쓴다.
- `proto`: 기록한 orma-collectd의 프로토콜 버전이다. 1.20 전의 기록에는 없다. 보고서는 이것으로 기록에 없을 수 있는 필드를 가린다.

`event_lines.jsonl`은 기록하는 동안 orma-collectd와 ormad가 클라이언트에 보낸 알림(다른 기록의 종료, 수집 지점 없음, chain 경보 등)이다. 한 줄이 JSON 하나이고, `orma record show`와 보고서 5절에 나온다. 그 기록 자신의 종료 알림은 파일을 닫은 뒤에 나가므로 들어 있지 않다. 1.20 전의 기록에는 이 파일이 없고, 그래도 열린다.

## 6. 분석과 내보내기

```bash
orma analyze <directory> [--chain NAME=T1,T2,...[:first]]... [--latest-node REGEX]... [--json] [--summary | --only SECTION,...] [--node REGEX]
orma compare --before DIR... --after DIR... [--chain NAME=T1,T2,...[:first]]... [--latest-node REGEX]... [--json]
orma capa-draft <directory> [--chain NAME=T1,T2,...[:first]]... [-o FILE]
orma export <directory> -o out.csv [--metric M]...
orma report <directory> [-o report.html]
```

- `analyze`는 이벤트 기록을 transport, wakeup, dispatch, callback 구간으로 나누고, 메시지별, 콜백별 표와 tail 요약(p50, p90, p99, max)을 출력한다. CSV는 `<directory>/analysis/`에 기록한다. `summary.csv`에는 p99.9도 있다(`n,p50_ns,p90_ns,p99_ns,p999_ns,max_ns,name`).
- `analyze`의 `<directory>`에는 `orma record -o DIR`의 `DIR`도 사용 가능하다. 그 아래에 기록이 하나면 그 기록을 분석하고, 여러 개면 목록을 출력하고 종료한다.
- 출력은 아래 옵션으로 좁힌다. CSV에는 옵션과 관계없이 전부 기록한다.

  | 옵션 | 출력 |
  | --- | --- |
  | `--json` | 표 대신 JSON 객체 하나를 한 줄로 출력한다. 시간은 ns다 |
  | `--summary` | chain의 단계별 지연, 느린 콜백, 구독 유실, CPU 사용, 측정의 신뢰도만 담은 요약(아래). 읽는 순서는 [diagnosis.md](diagnosis.md)에 있고, `orma guide`로도 출력된다. `--json`이 없으면 짧은 표로 출력한다. `--only`와 함께 사용 불가능하다 |
  | `--only SECTION,...` | `transport`, `callbacks`, `executors`, `subscriptions`, `flows`, `spans`, `chains`, `nodes` 중 고른 부분 |
  | `--node REGEX` | 이름 전체가 정규식에 맞는 노드의 행. 토픽과 chain의 행은 노드에 속하지 않으므로 그대로 출력한다 |

- `--json`의 `latency`는 시간 표의 행 목록이다. 행마다 `table`, `entity`, `name`, `node`, `n`, `p50_ns`, `p90_ns`, `p99_ns`, `p999_ns`, `max_ns`가 있다. `recording`에는 기록 디렉터리가 있고, 나머지 키는 고른 부분의 이름(`chains`, `nodes` 등)이다. `table`이 `chain step`과 `chain first output`인 행에는 `chain`(chain 이름), `step`(단계 번호, 1부터), `topic`(토픽 이름)도 있다. `tail context`는 JSON에 없으므로 `tails.csv`를 읽는다.
- `--summary --json`은 아래 키를 가진 JSON 객체 하나를 한 줄로 출력한다. `null`은 측정하지 않은 값이고, `0`은 측정한 결과가 0인 값이다. 원인은 판정하지 않는다.

  | 키 | 값 |
  | --- | --- |
  | `chains[]` | `name`, `mode`, `source`(첫 토픽), `published`(첫 토픽의 발행 수), `complete`(마지막 토픽의 발행 중 첫 토픽까지 이어진 수), `broken`(이어지지 않은 수), `steps` |
  | `chains[].steps[]` | `step`, `topic`, `n`, `outputs`, `p50_ns`, `p90_ns`, `p99_ns`, `max_ns` |
  | `callbacks` | `total`(콜백 수), `slowest_by_p99`(벽시계 시간의 p99가 큰 콜백 5개까지의 `name`, `entity`, `n`, `hz`(기록 전체의 평균 빈도), `busy_pct`(콜백 안에 있던 시간의 비율)와 시간) |
  | `subscription_loss` | `subscriptions`(구독 수), `measured`(유실을 센 구독 수), `lost`(유실의 합), `with_loss`(유실이 있는 구독 수), `most_lost`(유실이 많은 구독 5개까지) |
  | `subscription_loss.most_lost[]` | `topic`, `node`, `entity`, `taken`, `lost`, `windows_measured`(유실을 센 window 수), `windows`(구독이 있던 window 수) |
  | `cpu` | `cpus`(CPU 수), `cpus_over_90_pct`(평균 90%를 넘은 CPU 수), `host_pct`, `busiest_cpus`(`cpu`, `busy_pct`), `busiest_processes`(`pid`, `name`, `cpu_pct`), `busiest_threads`. 목록은 5개(`busiest_threads`는 15개)까지이고 %는 CPU 하나를 100으로 센 값의 기록 전체 평균이다 |
  | `cpu.busiest_threads[]` | `pid`, `tid`, `name`, `nodes`(이 스레드가 콜백을 실행하는 노드), `schedule`(정책과 우선순위), `cpus`(실행된 것을 본 CPU), `callback_pct`(콜백 안에 있던 시간), `run_pct`(실행된 시간), `wait_pct`(실행할 준비가 됐지만 CPU를 받지 못한 시간) |
  | `measurement` | `state`(기록의 `state`), `duration_s`, `events`, `events_lost`(`total`과 `shm_ring`, `ormad_ring`, `lttng`), `takes_not_paired`, `options_off`, `not_measured` |
  | `measurement.options_off` | 기록 시 활성화하지 않은 옵션(`sched`, `rmw`, `loss`, `dds`, `futex`, `gpu`) |
  | `measurement.not_measured[]` | 측정하지 못한 항목 `item`과 이유 `reason`. 항목에 따라 개수 `n`, `processes`, `topics`, `gap_ns`가 있다 |
  | `recording`, `records`, `windows` | 기록 디렉터리, 읽은 이벤트 수, window 수 |

  - 단계의 시간은 첫 토픽의 발행에서 그 발행으로 만든 첫 출력까지다. `n`은 그런 첫 출력의 수, `outputs`는 이후의 출력까지 센 수다.
  - 도달한 발행이 없는 단계는 `n`이 `0`이고 시간이 `null`이다.
  - `not_measured`에는 유실을 센 window가 없는 구독, 부착되지 않은 수집 지점(`probes_missing`), 값이 빈 구간(`gaps`), chain이나 콜백 이벤트가 없는 기록, 마무리되지 않은 기록이 들어간다.
  - `run_pct`와 `wait_pct`는 커널의 카운터다. 기록이 끝나기 전에 종료된 스레드는 `run_pct`를 window의 CPU 사용률로 구하고 `wait_pct`는 `null`이다.
- `compare`는 기록을 두 묶음으로 나눠 chain의 단계별 지연을 비교한다. 같은 코드도 실행마다 지연이 다르므로 묶음마다 여러 번 실행해 기록한다.
  - `--before`와 `--after`에는 기록을 여러 개 지정한다. 기록이 아닌 디렉터리를 지정하면 바로 아래의 기록을 전부 사용한다. `orma record -o DIR`을 실행마다 같은 `DIR`로 반복하면 `DIR` 하나가 묶음이 된다.
  - 기록마다 `analyze --summary`로 단계의 p50과 p99를 구하고, 묶음마다 그 값들의 중앙값과 범위(최소, 최대)를 출력한다. 차이는 `after`의 중앙값에서 `before`의 중앙값을 뺀 값이다.
  - 이름, 방식, 토픽이 모두 같은 chain끼리 비교한다. 한 묶음에만 있는 chain은 차이 없이 출력한다.
  - `ranges overlap`은 두 범위가 겹치는지다. 실행이 적으면 바꾸지 않은 단계도 우연히 겹치지 않을 가능성이 있다. 묶음에 값이 있는 실행이 하나면 `-`다.
  - `--json`은 아래 키를 가진 JSON 객체 하나를 한 줄로 출력한다. `null`은 측정하지 않은 값이다.

  | 키 | 값 |
  | --- | --- |
  | `chains[]` | `name`, `mode`, `source`, 묶음별 합 `complete`와 `broken`(`before`, `after`), `steps` |
  | `chains[].steps[]` | `step`, `topic`, 묶음별 표본 수의 합 `n`, `p50_ns`, `p99_ns` |
  | `p50_ns`, `p99_ns` | `before`와 `after`(각각 `runs`, `median`, `min`, `max`), `diff_ns`, `diff_pct`, `ranges_overlap` |
  | `before`, `after` | `runs[]`(기록마다 `recording`, `state`, `events_lost`, `not_measured`, `options_off`, `host_cpu_pct`, `cpus_over_90_pct`), `subscription_loss`(`lost`, `measured`, `subscriptions`의 합) |
  | `options_differ` | 일부 기록에서만 활성화한 옵션. 옵션마다 관측 비용이 다르므로 비어 있어야 같은 조건이다 |
- `capa-draft`는 기록의 chain으로 capa 체인 파일의 초안을 만든다. capa는 스레드의 우선순위와 CPU를 정하는 별도 패키지다.
  - 기록에서 본 것만 채운다. 토픽마다 발행한 노드를 stage로 적고, 그 콜백의 빈도와 가장 긴 벽시계 시간, 스레드의 정책과 실행된 CPU를 주석으로 적는다.
  - 기록으로 알 수 없는 값은 `TODO`다. `target`, `policy`, `priority`, `cpus`와, 발행 노드가 하나로 정해지지 않은 stage의 `node`가 해당한다. `TODO`가 남은 파일은 capa가 거절한다.
  - `criticality`, `deadline_ms`, 콜백 그룹의 라벨은 파일 맨 위의 주석에 설명만 적는다.
  - 여러 노드가 스레드 하나를 공유하면 주석으로 알린다. capa는 스레드마다 스케줄을 하나만 적용한다.
  - 기록에 chain이 없고 `--chain`도 없으면, 기록에서 본 노드별 입력과 출력의 연결을 출력하고 종료 코드 1로 끝난다.
  - `-o`가 가리키는 파일이 이미 있으면 덮어쓰지 않고 실패한다.
- 콜백은 `/node timer Symbol`, `/node sub /topic`처럼 노드, 종류, 토픽(없으면 서비스나 함수 이름)으로 표시된다. `callbacks.csv`와 `summary.csv`의 `name` 열에도 같은 이름을 기록한다. `callback` 열의 id는 `windows.jsonl`의 id와 같다.
- 메시지별 표(`deliveries.csv`)에는 전달 경로(`path`), take에서 콜백 시작까지(`deliver_ns`), rclpy 변환(`py_convert_ns`) 열이 있다. 요약에는 경로별 transport latency, take -> callback start, rclpy 변환, hold 표가 있다([instrumentation.md](instrumentation.md) 2.13).
- `--gpu`, `--futex`로 기록했으면 `callbacks.csv`에 콜백 한 번마다 CUDA driver 호출 시간(`cuda_ns`), 그중 synchronize 시간(`cuda_sync_ns`), futex 대기(`futex_ns`) 열이 추가되고, 요약에도 같은 tail 표가 추가된다.
- `--dds`로 기록했으면 `publishes.csv`에 발행마다 발행에서 DDS write 시작까지 걸린 시간과 write 시간을 기록한다.
- `--rmw`로 기록했으면 `rmw_calls.csv`에 `rmw_publish` 호출과 메시지를 받은 `rmw_take_with_info` 호출마다 토픽, 구독, 끝난 시각, 호출 시간을 기록하고, 요약에 두 tail 표가 추가된다.
- window에 장비 상태(`host`)가 있으면 `tails.csv`도 기록한다.
  - 표와 entity마다 p99 이상인 sample(최대 10개)을 골라, 그 sample이 나온 window의 장비 상태를 추가한다.
  - 열은 그 스레드가 실행된 CPU의 최저 clock(스레드를 모르면 전체 CPU), 가장 뜨거운 thermal zone, throttle 횟수, GPU별 clock, 온도, clock 제한 이유다.
  - 요약 끝의 `tail context`는 표마다 가장 나쁜 entity의 max를 같은 정보와 함께 한 줄로 출력한다.
  - 장비 상태는 window 단위 값이다.
- `analyze --chain`은 이벤트 기록에서 그 chain을 다시 재어 `analysis/chains.csv`에 기록한다. 형식은 7절과 같고, 기록 시 chain을 지정하지 않았어도 된다.
- `report`는 기록 하나를 HTML 파일 한 개로 출력한다. 기본 위치는 `<directory>/report.html`이다. 외부 파일 없이 브라우저로 열린다. 절은 다음 순서다.
  1. 머신 전체. 호스트 전체 CPU를 관측한 프로세스, 이름이 붙은 다른 프로세스, 나머지 프로세스, 어느 프로세스에도 들지 않은 CPU로 나눈 그래프와, 메모리 사용량(전체 - available, GiB와 %)을 같은 방식으로 나눈 그래프다. 각 값의 평균, p50, p99, max 표와, 다른 프로세스 표(창마다 CPU가 가장 많은 8개와 메모리가 가장 큰 8개, `comm`과 pid만 기록한다)가 있다. 그 아래 클럭, 온도, GPU, `/dev/shm`, 디스크, 네트워크, interface의 drop과 error, UDP `RcvbufErrors`와 `InErrors`의 시계열이 있다.
     전력 센서마다 W 그래프, 평균, p50, p99, max, 값이 있던 시간의 에너지(Wh)도 1절에 있다. 센서는 더하지 않는다.
  2. 프로세스별 CPU 히트맵과 메모리 그래프. PSS를 기록했으면(`--pss`) PSS, 아니면 RSS다. RSS는 공유 page를 프로세스마다 세므로 합이 사용량보다 클 수 있다.
  3. 토픽별 발행 빈도 히트맵(평소 빈도 대비 떨어진 구간 표시).
  4. 토픽 표. 토픽을 누르면 그 토픽의 빈도, 발행 노드의 프로세스 CPU, 발행 콜백의 실행 시간과 빈도, 입력 토픽 빈도, 메시지 크기(`--bandwidth`), 구독마다 수신/발행 비율, 기록 전체의 수신/발행(`orma topic loss`의 `since start %`와 같은 규칙), `--loss`로 기록했으면 전송 중 손실과 history에서 밀려난 수를 같은 시간축에 보인다. DDS마다 셀 수 있는 값은 [instrumentation.md](instrumentation.md) 5.6에 있다.
  5. 값이 없는 것과 그 이유. 찾지 못한 수집 지점(`probes_missing`)과 이유, 선택 수집 옵션마다 이 기록에서 켜졌는지와 그 옵션이 채우는 필드다.
  6. 모든 필드의 요약. 창 기록의 모든 필드를 entity마다 접힌 표로 보인다. 숫자는 값이 있는 창 수, 평균, p50, p99, max다. 어느 창에도 값이 없던 필드는 이유와 함께 절 끝에 있다(옵션이 꺼짐, 수집 지점이 없음, 기록한 orma의 프로토콜에 그 필드가 없음, 그 장비나 프로그램에만 있는 값, 또는 기록이 이유를 말하지 않음).
  7. 이 보고서에 없는 것과 그것을 보는 명령(`orma analyze`, `orma analyze --chain`, `orma deadline`, `orma export`, `orma record show`).
  - 발행 노드의 프로세스가 끝난 뒤의 창은 3절에서 따로 칠하고(발행 process 없음), 평소 빈도와 빈도 저하는 발행자가 살아 있던 창으로만 판단한다. 기록 중에 시작한 구독은 시작한 창을 판정하지 않는다.
  - 프로세스가 끝난 창부터 그 프로세스의 메모리 값은 비어 있다.
  - 같은 프로그램을 껐다 켜면(같은 `comm`과 같은 node 이름, node가 없으면 같은 `comm`, 산 시간이 겹치지 않음) 2절부터 한 줄로 합치고 pid를 모두 적는다. 2절 아래에 pid마다 산 구간이 나온다. 같은 이름의 프로세스가 동시에 살았으면 합치지 않는다. pid가 같아도 시작 시각이 다르면 다른 프로세스다. 기록 파일은 바꾸지 않는다.
  - 값이 없는 칸은 0으로 세지 않고 비운다. 예를 들어 CPU 값이 없는 프로세스가 하나라도 있는 창에서는 관측한 프로세스의 CPU 합도 비운다.

기능마다 보이는 곳:

| 기능 | 보고서 | CLI | rqt |
| --- | --- | --- | --- |
| endpoint마다의 QoS | 4절 토픽 패널의 발행자와 구독 | `orma topic info`, `orma topic loss`, `orma node sub`의 QoS 열 | Topics 표의 `publisher QoS`, Subscriptions 표의 `QoS` |
| 손실과 센 방법(`lost_by`, `seq_lost`, `transport_lost`, `history_evicted`) | 4절 구독 그래프 | `orma topic loss`(모두), `orma node sub`(`lost`, `lost by`) | Subscriptions 표의 `lost`, `lost by`, `seq lost`, `DDS lost`, `evicted` |
| Fast DDS segment 경고 | 4절 토픽 패널 | `orma topic loss` 표 아래 | Topics 표의 `msg size` 칸 |
| 다른 프로세스 | 1절 | `orma top`의 `cpu by process` 줄과 `other processes` 표 | Host tab의 Other processes |
| 전력 | 1절 | `orma top`의 `power` 표 | Host tab의 System |
| 없는 수집 지점과 이유 | 5절 | `orma status`의 `probes missing` 표, `orma record show`, `orma check` | orma cost tab의 Probes missing |
| 기록 중의 알림 | 5절 | `orma record show`, 실시간 명령은 window 사이에 한 줄씩 | 창 아래 알림 표(연결한 뒤), Recordings tab의 `Show` |
| 다시 시작한 프로그램 | 2절의 한 줄과 pid별 산 구간 | `orma node cpu`, `orma node info`, `orma top`(4절) | Processes tree의 프로세스 이름 |
| 값끼리의 규칙 | 맨 위 | `orma check DIR` | Checks tab(window마다) |

보고서와 기록에 들어가는 값:

| 값 | 수집 | 창 기록(`windows.jsonl`) | 보고서 |
| --- | --- | --- | --- |
| 호스트 CPU, 메모리, 디스크, 네트워크, 온도, 클럭, GPU | 늘 | 있다 | 1절 그래프, 6절 |
| 관측하지 않은 프로세스의 CPU와 RSS(상위 8+8, 나머지 합, 귀속 없는 CPU) | 늘 | 있다(`other_processes`) | 1절, 6절 |
| 관측한 프로세스의 CPU, RSS(`RssAnon`, `RssFile`, `RssShmem` 포함) | 늘 | 있다 | 2절, 6절 |
| 관측한 프로세스의 PSS | `--pss` | 있다 | 2절, 6절 |
| 스레드, 노드, executor, 콜백, 흐름, span, chain | 늘(chain은 `--chain`) | 있다 | 4절 일부, 6절 |
| 토픽의 발행 빈도, hop, 구독의 수신 빈도, `lost` | 늘 | 있다 | 3, 4절, 6절 |
| 메시지 크기(`bw_bps`) | `--bandwidth`, uprobe 방식만 | 있다 | 4절, 6절 |
| `seq_lost`, `transport_lost`, `history_evicted` | `--loss` | 있다 | 4절, 6절 |
| rmw 호출 시간, DDS write 시간 | `--rmw`, `--dds` | 있다 | 6절 |
| CUDA, futex, 콜백 안 CPU, 콜백별 할당 | `--gpu`, `--futex`, `--sched`, `--malloc` | 있다 | 6절 |
| 전력(RAPL, INA3221)과 없는 이유 | 늘 | 있다(`host.power`) | 1절, 6절 |
| endpoint마다의 QoS | 늘(endpoint를 만드는 것을 본 경우) | 있다(`qos`, `publisher_qos`) | 4절, 6절 |
| 프로세스의 Fast DDS SHM segment | 늘 | 있다(`fastdds_shm`) | 4절 경고, 6절 |
| 부착되지 않은 수집 지점과 이유 | 늘 | 있다(`agent.probes_missing`, `meta.json`) | 5절 |
| 기록 중의 알림 | 늘 | `event_lines.jsonl` | 5절 |
| 다시 시작한 프로세스의 산 구간 | 늘 | 없다. 보고서가 창에서 다시 만든다 | 2절 |
| 창별 지연 히스토그램 | 늘 | 있다(`hists`) | 없다. `orma export --metric hists` |
| 메시지 하나, 콜백 실행 한 번 | 이벤트 기록(`--kind events`) | 이벤트 파일 | 없다. `orma analyze` |

- `export`는 `windows.jsonl`을 CSV(`t_mono_ns,t_real_ns,metric,id,field,value`)로 변환하고 `meta.json`을 `<출력 이름>.meta.json`으로 복사한다. `--metric`으로 `processes`, `threads`, `nodes`, `executors`, `callbacks`, `topics`, `subscriptions`, `flows`, `spans`, `chains`, `host`, `agent`, `other_processes`, `hists` 중에서 고르고, 생략하면 전부 내보낸다.
  - 값의 목록과 항목의 목록은 `<필드>.<번호>`로 나간다. 항목에 `path`나 `publisher`가 있으면 번호 대신 그 값이다(`qos.0.reliability`, `publisher_qos.<발행자 id>.qos.depth`, `paths.net.takes`, `fastdds_shm.own_bytes.0`, `agent`의 `probes_missing.0.reason`). id의 목록(`nodes`, `publishers` 등)은 entity 행끼리 잇는 값이라 나가지 않는다.
  - `host`의 id는 `cpu:<n>`(`mhz`, `busy_pct`), `usage`(호스트 전체 `cpu_pct`), `thermal:<zone>`, `throttle:<name>`, `net:<interface>`, `udp`, `gpu:<index>`, `disk:<name>`, `engine:<name>`, `memory_bus`, `power:<출처>:<센서>`(`watts`), `power:<출처>`(값이 없는 이유 `missing`), `memory`, `shm`, `shm:<소유자>`다. `memory`는 `/proc/meminfo`의 값(`shmem_bytes` 포함), `shm`은 `/dev/shm` 전체, `shm:<소유자>`는 `orma top`의 `shm` 표의 행이다.
  - `other_processes`의 id는 이름이 붙은 프로세스의 pid, 나머지 합(`rest`), 어느 프로세스에도 들지 않은 CPU(`unattributed`)다.
  - `hists`는 entity마다 지연 필드의 히스토그램이다. `<필드>.scheme`은 `log2`이고, `<필드>.<i>`는 0이 아닌 칸 i의 개수다. 칸 i는 `[2^i, 2^(i+1))` ns다.
  - 다시 시작한 프로세스의 산 구간(`State.lives`)은 기록에 없어 내보내지 않는다. 보고서는 창에서 같은 값을 다시 만든다.
  - `processes`에는 `rss_bytes`를 나눈 `rss_anon_bytes`, `rss_file_bytes`, `rss_shmem_bytes`(`/proc/<pid>/status`의 `RssAnon`, `RssFile`, `RssShmem`)가 있다. `rss_shmem_bytes`는 그 프로세스가 매핑해 접근한 공유 메모리 page다. 여러 프로세스가 같은 segment를 매핑하면 각 프로세스에 모두 들어간다.

## 7. chain과 반응 시간

chain은 토픽의 순서다. 첫 토픽의 발행부터 뒤 토픽의 발행까지 걸린 시간을 단계마다 잰다.

```bash
orma record --max-duration 60 --chain perception=/camera/image,/detections,/tracks
orma analyze <directory> --chain reaction=/obstacle,/trajectory,/control_cmd:first
```

실시간으로는 rqt의 Chains tab에서 본다. CLI에는 chain 실시간 보기가 없다.

`orma path`는 두 노드 사이의 경로를 찾아 `--chain`에 바로 사용 가능한 토픽 순서로 보여 준다. 최근 window의 발행자와 구독자를 따라가며, 한 경로에서 같은 노드를 두 번 지나지 않는다.

```bash
orma path /camera_node /control_node
orma path --record <directory>                  # every chain its measured links make
orma path /camera_node /control_node --via /tracker --max-nodes 8 --skip-node /debug --skip-topic /viz
```

```text
1. /camera/image,/detections,/tracks
   /camera_node -> /detector -> /tracker -> /control_node
2. /camera/image,/points,/grid
   /camera_node -> /depth -> /mapper -> /control_node
   2 node(s) with no measured link from input to output
```

- `--record DIR`은 실행 중인 시스템 대신 기록을 읽는다. 시작 노드와 끝 노드를 주지 않으면, 노드 안의 입력과 출력이 이어진 것이 측정된 연결만 따라 chain을 모두 찾아 긴 것부터 보여 준다. 마지막 토픽을 받아 다른 토픽을 발행하지만 연결이 측정되지 않은 노드도 함께 적는다.
- `--json`은 JSON 객체 하나를 출력한다. 시작과 끝을 주면 `paths`(`nodes`, `topics`, `unknown`), 주지 않으면 `chains`(`topics`, `nodes`, `messages`, `unlinked`)이고, `complete`가 `false`면 일부만 찾은 것이다.
- 입력에서 출력으로 이어진다는 flow가 측정되지 않은 노드 수를 함께 적고, 그 수가 적은 경로를 먼저 보여 준다. 같은 노드가 받고 내보내도 서로 무관할 가능성이 있으므로, 잴 경로는 사용자가 고른다.
- flow는 트래픽이 있어야 측정된다. 트래픽이 없던 경로는 후보로만 나온다.
- 경로는 100개까지 보여 준다. 더 있으면 그렇게 알리므로 `--via`나 `--skip-node`로 좁힌다.

chain을 잇는 방식은 둘이다.

- `lineage`(기본): 메시지마다 첫 토픽의 시각을 붙여 전달한다. 노드 안에서는 stamp, 콜백 입력, 최신 입력 순서로 잇는다. stamp를 이어 주는 pipeline에 사용한다.
- `first`(마지막 토픽 뒤에 `:first`를 한 번 적는다): 첫 토픽의 발행마다 다음 토픽의 첫 발행을 차례로 찾는다. 입력을 받기 전에 시작한 콜백의 출력도 그 입력의 결과로 센다. 다 끝나기 전에 첫 토픽이 다시 발행되면 앞 것은 broken이다. stamp를 잇지 않는 노드(planning 등)에 사용하고, 첫 토픽의 주기가 chain latency보다 길어야 한다.

측정 조건:

- chain의 토픽을 발행하는 프로세스가 모두 관측되어야 한다. 관측하지 않은 프로세스를 거치면 broken이 늘어난다.
- 각 단계는 첫 토픽부터 그 토픽의 발행까지다. 마지막 단계가 e2e다.
- `analysis/chains.csv`의 열은 `chain,mode,step,topic,t_source_ns,latency_ns`다. `step` k(1 이상)의 줄은 첫 토픽의 발행에서 `topics[k]`의 발행까지 걸린 시간이다. 첫 토픽의 발행마다 `step` 0의 줄(`latency_ns` 0)도 있다. 그래서 다음 토픽에 닿지 못한 instance도 CSV에 남는다. 이 줄이 없는 이전 CSV도 `orma deadline`이 읽는다.

`--latest-node RE`:

- 입력이 여럿인 노드의 출력을 각 입력 토픽에서 가장 최근에 받은 메시지와 잇는다. RE는 노드 이름 전체에 맞춘다.
- 이벤트 기록이면 기록한 뒤에도 `orma analyze`와 `orma compare`의 `--latest-node`로 지정 가능하다. 기록할 때 준 값 대신 사용한다.
- stamp로 입력 하나가 정해지면 그 연결을 먼저 사용하고, stamp가 모호하거나 맞지 않는 경우에만 최신 입력으로 잇는다.
- 입력을 모았다가 나중에 처리하는 노드에서는 연결이 틀리므로, 고른 노드에만 사용한다.

### 갈라지고 합쳐지는 경로

chain 하나는 한 줄로 이어진 경로다. 경로가 갈라지거나 합쳐지면 처음부터 끝까지의 경로마다 chain을 하나씩 적는다.

```bash
orma record --max-duration 60 \
  --chain camera=/image,/objects,/cmd \
  --chain lidar=/cloud,/obstacles,/cmd
```

합치는 노드의 출력은 각 chain에서 그 출력에 실제로 쓰인 입력과 이어진다.

| 합치는 방법 | 잇는 기준 |
| --- | --- |
| flux의 `Join` | flux가 알려 주는, 콜백에 넘긴 프레임. stamp가 서로 다르거나 `latest` 입력이어도 된다 |
| 입력의 stamp가 모두 같고, 출력도 그 stamp를 가진다(`message_filters`의 `TimeSynchronizer` 등) | stamp |
| 입력마다 가장 최근 메시지를 쓴다 | `--latest-node` |
| stamp가 다른 입력을 묶는다(`ApproximateTime` 등) | 콜백을 실행시킨 입력만 잇는다. 나머지 chain은 broken이 된다 |

- `Join`이 어떤 입력 없이 실행되면 그 출력은 그 입력의 chain에서 broken으로 센다.
- `latest` 입력과 `--latest-node`로 이은 chain의 e2e는 출력할 때 그 입력이 얼마나 오래됐는지를 뜻한다. 입력 하나가 여러 출력에 쓰이면 출력마다 센다. 그런 단계가 있으면 `orma analyze`는 첫 토픽의 발행마다 가장 먼저 나온 출력만 센 `chain first output` 표를 추가한다. 입력이 출력에 처음 반영되기까지의 시간은 이 표에서 본다.
- 마감은 chain마다 준다. 어느 경로가 늦어도 그 경로의 chain에서 경보가 난다.

### 조기 deadline miss 탐지

chain에 e2e deadline을 주면, 단계가 시작될 때마다 첫 토픽의 발행부터 그때까지 걸린 시간을 그 단계의 제한과 비교한다. 제한을 넘으면 chain이 끝나기 전에 경보를 낸다. 방법은 Toba, Baruah, Azumi, "Enhancing Deadline Miss Early Detection for DAG Tasks with Variable Probabilistic Thresholds"(ACM TECS 2026)를 따른다. 갈라지는 경로를 함께 판정하는 `--joint`는 Toba, Azumi, "Deadline Miss Early Detection Method for DAG Tasks Considering Variable Execution Time"(ECRTS 2024)의 식 11을 따른다. 경보는 보고만 하고 다른 동작을 일으키지 않는다.

- 단계 k는 `topics[k]`의 발행부터 `topics[k+1]`의 발행까지다. 단계의 시작은 `topics[k]`의 발행이고, 단계 시간에는 전송, 대기, 실행이 함께 들어 있다.
- 경로가 갈라지거나 합쳐지면 경로마다 chain과 제한을 따로 만든다. 출력은 가장 늦은 입력을 기다리므로, 모든 경로의 경보를 함께 본다.
- 갈라지는 경로의 chain을 한 번에 주고 `--joint`를 지정하면, 갈라지기 전의 단계에서 모든 경로가 함께 deadline을 지킬 확률로 제한을 만든다(아래 "갈라지는 경로").

```bash
orma record --max-duration 600 --chain plan=/planning/trajectory,/control/cmd,/control/command:first
orma analyze <directory>
orma deadline eval <directory>/analysis/chains.csv --chain plan=/planning/trajectory,/control/cmd,/control/command:first \
     --deadline-ms 30 --threshold 1.0 --threshold 0.95 --threshold 0.8-1.0:time
orma deadline build <directory>/analysis/chains.csv --chain plan=/planning/trajectory,/control/cmd,/control/command:first \
     --deadline-ms 30 --threshold 0.8-1.0:time -o plan.json
orma record --max-duration 600 --chain-file plan.json
orma deadline watch plan.json
```

| 옵션 | 뜻 | 기본 |
| --- | --- | --- |
| `CHAINS_CSV` | `orma analyze`가 쓴 `analysis/chains.csv` | 필수 |
| `--chain NAME=T1,T2,...[:first]` | 그 CSV의 chain. 이름과 방식이 CSV와 같아야 한다. 여러 번 지정 가능 | 필수(`eval --limits`에서는 지정 불가능) |
| `--deadline-ms MS` | 첫 토픽의 발행부터 마지막 토픽의 발행까지의 deadline. 한 번이면 모든 chain, 여러 번이면 `--chain`의 순서대로 | 필수(`eval --limits`에서는 지정 불가능) |
| `--threshold` | 아래 표. `eval`은 여러 번 지정 가능 | 필수(`eval --limits`에서는 지정 불가능) |
| `--joint` | 갈라지기 전의 단계를 함께 판정하고(아래 "갈라지는 경로"), `eval`에서는 threshold마다 그 판정의 줄을 더한다 | 경로마다 판정 |
| `--limits FILE` | `eval`에서 제한을 만들지 않고 `build`가 쓴 파일의 chain, deadline, 제한으로 CSV의 모든 instance를 판정한다 | 없음 |
| `--bin-us US` | 분포의 칸 크기 | 100 |
| `--train SHARE` | `eval`에서 제한을 만드는 데 쓸 앞쪽 몫. 나머지로 평가한다 | 0.5 |
| `-o FILE` | `build`의 결과 파일 | 필수 |
| `--no-overdue` | `build`에서 끈다. 늦은 발행이 올 때만 경보를 낸다(아래 "시작하지 않은 단계") | 켠다 |

| threshold | 뜻 |
| --- | --- |
| `TH` | 모든 단계에 같은 확률. 1.0이면 deadline에서 남은 단계의 최댓값 합을 뺀 값이 제한이다 |
| `MIN-MAX:job` | 첫 단계는 MIN, 마지막 단계는 MAX. 그 사이는 남은 단계 수에 따라 올라간다 |
| `MIN-MAX:time` | 같은 방식이고, 단계마다 평균 시간을 작업량으로 쓴다 |

`build`의 계산:

1. 첫 토픽의 발행마다 단계 시간을 구한다. 마지막 단계까지 이어진 것만 쓴다. lineage chain에서 같은 단계가 여러 번 나오면 가장 이른 것을 쓴다. 끝까지 이어지지 않은 instance의 수와 몫을 출력하고, 몫이 5%를 넘으면 경고한다.
2. 단계마다 시간을 `--bin-us` 칸의 분포로 만든다. 칸 안의 시간은 칸의 윗 끝으로 올린다.
3. 단계 k부터 끝까지 남은 시간의 분포를 합성곱으로 구한다. 단계 시간은 서로 독립이라고 가정한다.
4. 단계 k의 제한은 그 시각에 시작해도 남은 시간이 deadline 안에 들 확률이 그 단계의 threshold 이상인 가장 늦은 시각이다. 0보다 작으면 그 threshold로는 처음부터 deadline을 지킬 수 없다는 뜻이다.

`eval`의 출력은 chain마다 threshold마다 한 줄이다. `--joint`가 있으면 `TH joint` 줄이 뒤따른다. `--limits`로 판정하면 파일의 threshold가 한 줄 나오고, 파일이 `--joint`로 만든 것이면 `TH joint`로 나온다. `TP`(경보, 실제로 늦음), `FP`(경보, 늦지 않음), `TN`, `FN`(경보 없이 늦음), accuracy, precision, recall, F-measure, 맞은 경보가 chain 끝보다 얼마나 앞섰는지(p50, 최소), 이미 deadline이 지난 뒤에 난 맞은 경보 수, 단계별 제한(ms)과 단계별 첫 경보 수다. 이 표는 끝까지 이어진 instance만으로 계산한다.

끝까지 이어지지 않은 instance는 그 아래 `incomplete` 표에 따로 나온다. 제한을 만든 앞쪽보다 뒤에 있고(`--limits`이면 모두), deadline이 CSV의 마지막 발행보다 앞선 것만 센다. 기록이 끝나서 이어지지 못한 instance를 빼기 위해서다. 이런 instance는 모두 miss로 본다. 시작하지 않은 첫 단계에서 그 단계의 제한이 지날 때 경보가 난 것으로 판정한다. 그보다 앞 단계가 늦게 시작했으면 그 단계의 경보다. 경보가 있으면 `TP`, 없으면(모든 단계가 제때 시작하고 끝 발행만 없음) `FN`이다. `ahead`는 맞은 경보가 deadline보다 얼마나 앞섰는지다.

갈라지는 경로(`--joint`):

```bash
orma deadline build <directory>/analysis/chains.csv --chain track=/image,/objects,/tracks,/brake \
     --chain path=/image,/objects,/path,/steer --deadline-ms 60 --deadline-ms 40 --threshold 0.9 --joint -o split.json
orma deadline eval <directory>/analysis/chains.csv --limits split.json
```

- 방식이 같고 첫 토픽부터 `topics[k]`까지가 같은 chain들은 단계 k를 공유한다. 단계 k의 시작은 그 chain들에서 같은 발행이다.
- 공유하는 단계의 제한은 그 시각에 시작해도 각 chain의 남은 시간이 그 chain의 deadline 안에 들 확률을 chain마다 구해 곱한 값이 threshold 이상인 가장 늦은 시각이다. 경로들의 시간은 서로 독립이라고 가정한다. 단계를 공유하는 chain은 그 단계에서 같은 제한을 받는다.
- threshold는 그 단계를 공유하는 chain들의 threshold 중 가장 큰 값이다. 그래서 `--joint`의 제한은 그 chain들 중 어느 chain의 경로마다 제한보다도 늦지 않다.
- 갈라진 뒤의 단계와 다른 chain과 공유하지 않는 단계는 `--joint`가 없을 때와 같다.
- threshold 1.0이면 공유하는 단계의 제한은 그 chain들의 경로마다 제한 중 가장 이른 것이다.
- 방식과 토픽이 모두 같은 chain 둘을 `--joint`에 주면 거절한다.
- 결과 파일의 맨 위에 `"joint": true`가 있다. 이 필드가 없는 파일은 경로마다 만든 제한이다. chain이 둘 이상이면 `instances`와 `thresholds`가 chain 순서의 목록이다. `thresholds`는 제한에 사용한 값이다.
- orma-collectd는 두 방식의 파일을 같게 다룬다. 단계마다 시작을 제한과 비교한다. 공유하는 단계에서 늦으면 그 단계를 공유하는 chain마다 경보가 하나씩 난다.
- `eval`에서 방식과 첫 토픽이 같은 chain이 둘 이상이면 `by source` 표가 더해진다. 첫 토픽의 발행마다 그 chain 중 하나라도 deadline을 넘기거나 끝나지 않으면 miss이고, 경보는 그 chain들의 경보 중 첫 것이다. 끝나지 않은 instance도 이 표에 들어간다.

실시간:

- `--chain-file`이나 `orma deadline watch`로 준 chain은 orma-collectd가 chain 토픽의 발행마다 단계의 시작을 제한과 비교한다.
- `orma deadline watch FILE`은 경보마다 한 줄을 바로 출력한다. 늦은 단계, 첫 토픽의 발행부터 걸린 시간, 제한, deadline, 발행 뒤 경보가 도착할 때까지 걸린 시간이 나온다. 시작하지 않은 단계의 경보는 `overdue, not started`로 나오고, 걸린 시간은 제한에 1 ns를 더한 값, 도착까지의 시간은 제한이 지난 뒤부터다. Ctrl-C를 누르면 모니터링의 chain을 시작 전으로 되돌리고 종료한다.
- window의 `chains[].early`에 deadline, deadline을 넘긴 instance 수(`misses`), 단계별 제한, 경보 수(`alarms`), 가장 늦은 시작(`worst_ns`)이 실린다. 아래의 `overdue` 수도 실린다.
- 경보가 있던 단계마다 window당 `chain_early_miss` event line 하나가 나온다. `orma record`가 기록 중에 출력한다. `--no-follow`로 시작한 기록의 경보는 `windows.jsonl`의 `chains[].early`에서 본다.

시작하지 않은 단계(`overdue`):

- 결과 파일의 deadline에 `"overdue": true`가 있으면(`build`의 기본), 단계의 제한이 지날 때까지 그 단계의 첫 토픽이 발행되지 않은 instance에 그때 경보를 낸다. 프레임을 버린 노드, 멈추거나 죽은 노드, 아직 계산 중인 콜백도 경보가 난다. deadline이 지날 때까지 마지막 토픽이 발행되지 않으면 miss로 센다.
- 경보는 instance와 단계마다 한 번이다. 제한이 지난 뒤에 온 늦은 발행은 경보를 다시 내지 않고 `worst_ns`만 바꾼다. 같은 instance가 한 토픽에 여러 번 발행하면 첫 발행으로 판정한다.
- 제한과 같은 시각의 발행은 늦지 않다. 경보는 제한보다 뒤의 시각에 닿았을 때 난다.
- `chain_alarm` 메시지의 `overdue`가 참이다. window에서는 단계의 `overdue`(`alarms`에 포함), chain의 `unfinished`(`misses`에 포함)로 센다. `chain_early_miss` event line에 `overdue` 수가 나온다.
- 경보가 난 뒤에 제한 안의 발행이 처리되면(그 발행의 기록이 늦게 도착한 경우) 경보는 그대로 두고 단계의 `overdue_on_time`, 마지막 토픽은 `unfinished_on_time`으로 센다. rmw 발행은 호출이 끝날 때 기록되므로, 호출이 제한 전에 시작해 제한 뒤에 끝나면 여기에 든다. 이런 instance를 `eval`과 `chains.csv`는 늦지 않다고 본다.
- 끄면(`--no-overdue`, 또는 `overdue`가 없는 이전 파일) 경보는 단계의 첫 토픽이 발행될 때만 난다. 앞 단계가 멈춰 발행하지 않으면 경보도 나지 않는다.
- 첫 토픽의 발행마다 다음 토픽으로 이어지지 않는 chain(예: 30 Hz 원천을 10 Hz 단계가 최신 것만 받는 경우)에서는 이어지지 않는 발행마다 경보가 난다. 이런 chain은 `--no-overdue`로 만들거나, 모든 발행이 이어지는 토픽을 첫 토픽으로 고른다. `build`의 경고가 이 경우다.
- `lttng` 방식의 프로세스가 있으면, 그 기록은 다음 window에 도착하므로 검사가 window 하나만큼 늦게 난다.

제약:

- `watch`의 경보가 바로 나오려면 측정하는 프로세스가 모두 `preload` 방식(`orma run`)이어야 한다. `uprobe`나 `lttng` 방식의 프로세스가 하나라도 있으면 window가 닫힐 때 나온다. window 길이는 기본 1 s다.
- `chain_early_miss` event line과 `chains[].early`는 window가 닫힐 때 나온다.
- 첫 단계의 시작은 첫 토픽의 발행이라 걸린 시간이 늘 0이다. 첫 단계의 경보는 제한이 0보다 작을 때만 나고, 그때는 모든 instance가 경보다.
- `first` chain에서 끝나기 전에 첫 토픽이 다시 발행된 instance(broken)는 분포에 들지 않는다. 오래 걸린 instance가 빠지므로 분포가 짧은 쪽으로 치우친다. 평가에서는 끝나지 않은 instance로 따로 센다. `overdue` chain에서는 그 instance가 더 나아가지 못하므로 다음 단계의 제한에서 경보가 난다.
- 실시간 경보 수는 단계마다 센다. 한 instance가 두 단계에서 경보를 내면 둘로 센다.
- rqt의 chain 칸은 deadline을 다루지 않는다.

### `orma react`

테스트 메시지를 입력 토픽에 발행하고, 출력 토픽마다 그 뒤 첫 발행까지의 시간을 잰다. orma가 토픽에 발행하는 명령은 이것뿐이다.

```bash
orma react --input /obstacle --type my_msgs/msg/Obstacle --msg '{x: 1.0, y: 2.0}' \
           --output /trajectory --output /control_cmd [--count N] [--period S] [-o out.csv]
orma react --input /points --type sensor_msgs/msg/PointCloud2 --bag rosbag/ --output /objects
```

| 옵션 | 뜻 | 기본 |
| --- | --- | --- |
| `--input TOPIC`, `--type PKG/msg/TYPE` | 발행할 토픽과 타입 | 필수 |
| `--msg YAML` | 메시지 내용(`ros2 topic pub`과 같은 형식). `header: auto`, `stamp: now`면 발행마다 그 시각을 넣는다 | `--bag`과 택일 |
| `--bag DIR` | 그 bag의 입력 토픽 메시지를 차례로 발행 | `--msg`와 택일 |
| `--output TOPIC` | 반응으로 볼 토픽. 여러 번 주면 그 순서로 단계가 된다 | 필수 |
| `--count N` | 발행 수 | `--msg`는 10, `--bag`은 그 토픽의 메시지 전부 |
| `--period S` | 발행 간격 | 1 s |
| `-o CSV` | 단계별 결과 CSV(`step`, `topic`, `n`, `p50_ns`, `p99_ns`, `max_ns`, `count`, `broken`) | 미출력 |

동작:

1. orma가 발행을 관측하도록 `orma run`과 같은 `preload` 환경으로 rclpy 발행 프로세스를 실행한다.
2. orma-collectd의 chain 설정에 `first` chain `react-<pid>`(`[입력, 출력...]`)를 추가한다. 선택이 모든 프로세스가 아니면 발행 프로세스를 선택에 추가하고, 선택이 없으면 모든 프로세스를 고른다.
3. 입력 토픽에 구독자가 연결되고(최대 10 s 대기) orma-collectd가 발행 프로세스를 보면 발행을 시작한다.
4. 발행이 끝나면 window 두 개를 더 받은 뒤 chain 설정과 선택을 되돌린다. Ctrl-C로 종료해도 되돌린다.

```text
react-52011 (first): /obstacle -> /trajectory -> /control_cmd, published 10
steps
  step  topic         n   p50     p99     max
  1     /trajectory   10  12.3ms  14.1ms  14.1ms
  2     /control_cmd  10  15.0ms  17.8ms  17.8ms
count 10, broken 0
note: n and max are exact; p50 is the n-weighted mean of the window p50s (an estimate), p99 the largest window p99 (an upper bound)
```

- 결과는 window별 chain 행을 합친 값이다. n과 max는 정확한 값이고, p99는 window별 p99의 최댓값이라 전체 p99의 상한이며, p50은 window별 p50을 n으로 가중 평균한 근삿값이다.
- 메시지 내용으로 반응을 판정하지 않고, 입력 뒤 그 토픽의 첫 발행을 반응으로 본다. 입력 토픽에 다른 발행자가 있으면 그 발행도 첫 토픽의 발행으로 센다.
- 출력 토픽을 발행하는 프로세스도 관측되어야 한다. 그 프로세스를 `preload`나 `lttng`로 실행하거나, 미리 `orma node cpu --pid PID`나 rqt로 고른다.
- `--period`는 chain latency보다 길게 지정한다. 짧으면 앞 발행이 broken이 된다.

## 8. span

콜백 안의 구간을 코드에 표시하면 `orma span`에 그 구간의 길이가 나온다. 사용자가 표시한 구간만 나온다.

- C, C++: 패키지 `orma_span`의 `liborma_span.so`를 링크하고 헤더 `orma_span/span.h`를 사용한다.
- Python: 같은 패키지의 decorator를 사용한다. `package.xml`에 `orma_span`을 `exec_depend`로 추가한다.

```c
#include <orma_span/span.h>

orma_span_begin("preprocess");
/* ... */
orma_span_end("preprocess");
```

```cpp
#include <orma_span/span.h>

void Node::on_image(const Image & msg)
{
  orma::Span s("preprocess");   // begin at construction, end at destruction
  // ...
}
```

```cmake
find_package(orma_span REQUIRED)
target_link_libraries(my_node orma_span::orma_span)
```

```python
from orma_span import span


@span("plan")          # one span per call
def plan(self, msg):
    ...
```

- orma가 주소로 begin과 end를 이으므로, 이름에는 정적 수명의 문자열(문자열 literal)을 넘긴다. 같은 이름의 begin과 end에는 같은 문자열을 넘긴다.
- orma가 부착되지 않은 프로세스에서는 빈 함수라 호출 비용만 든다. 활성화 옵션은 없다.
- `preload`와 `lttng`은 같은 이름의 함수로 가로채고, `uprobe`는 프로세스가 로드한 `liborma_span.so`에 부착한다. 세 방식 모두 같은 값을 낸다.
- 행은 같은 프로세스 안의 (이름, 이름 문자열 주소, 감싼 콜백, 감싼 span)마다 하나다. 같은 콜백 안 두 곳에 같은 이름을 쓰면 두 행이 되고, 이름 뒤에 주소 끝 여섯 자리(`step #a1b2c3`)가 추가된다. 짝 없는 end는 버린다.
- C, C++에서 같은 라이브러리 안의 같은 내용 문자열 literal은 compiler와 linker가 하나로 합칠 수 있고, 그러면 두 곳이 한 행으로 합쳐진다. 구별하려면 이름을 다르게 지정한다. Python decorator는 decorator마다 버퍼가 따로 있어 항상 구별된다.
- ROS가 아닌 프로세스도 `orma run`으로 실행하면 span이 나온다. 콜백 열은 `-`, 노드 열은 `unlinked`다.
- Python decorator는 함수 호출 한 번을 span 하나로 잰다. 함수 안의 일부 구간만 재려면 그 부분을 함수로 분리해 decorator를 적용한다. decorator는 이름을 한 번 버퍼에 담아 그 주소를 사용하므로 정적 문자열 제약이 없다.
- Python decorator는 orma가 부착되지 않아도 호출마다 약 0.3 us(ctypes 호출 두 번)가 든다. 1 kHz 이하로 실행되는 콜백 안의 함수에 사용한다.

## 9. /diagnostics

`orma_diagnostics` 노드는 orma-collectd의 클라이언트로 연결되어 window마다 `/diagnostics`(`diagnostic_msgs/DiagnosticArray`)를 발행한다. rqt_robot_monitor나 diagnostic_aggregator로 본다.

```bash
ros2 launch orma_diagnostics orma_diagnostics.launch.py rules:="[/path/a.yaml, /path/b.yaml]"
ros2 run orma_diagnostics orma_diagnostics --ros-args -p rules:="[/path/a.yaml, /path/b.yaml]"
```

`rules`는 규칙 파일의 목록이다. 파일이 하나여도 `[/path/rules.yaml]`처럼 목록으로 쓴다. 각 파일의 항목을 순서대로 모두 검사하고, 같은 규칙이 여러 파일에 있으면 항목이 모두 들어간다. 한 파일이라도 형식이 틀리면 그 파일 경로를 붙인 오류로 노드가 끝난다.

규칙 파일은 맨 위 `orma` 아래에 규칙 이름마다 항목 목록을 둔다. 예시는 패키지의 `config/rules.yaml`이다.

```yaml
orma:
  callback_us:
    - match: "sub\\(/scan\\)"
      warn: 5000
      error: 20000
  topic_hz_min:
    - match: /scan
      warn: 9.0
      error: 5.0
```

- capa 체인 파일과 한 파일에 둘 수 있다. 맨 위에는 `orma`와 `capa`만 오고, `orma_diagnostics`는 `capa` 아래를 읽지 않는다.
- 맨 위에 규칙 이름을 둔 옛 형식은 `orma` 아래로 옮기라는 오류로 거절한다.

| 규칙 | `match`가 매칭하는 이름 | 값 |
| --- | --- | --- |
| `callback_us` | 콜백 이름(`sub(/scan)` 등, 4절) | 콜백 실행 시간(us) |
| `topic_hz_min` | 토픽 이름 | 발행 Hz(작을수록 나쁨) |
| `topic_hop_us` | 토픽 이름 | transport latency(us) |
| `topic_age_us` | 토픽 이름 | 받을 때의 데이터 나이(`now - header.stamp`, us). 그 토픽의 모든 구독자를 합친 값 |
| `sub_loss_pct` | 구독의 토픽 이름 | loss% |
| `chain_e2e_us` | chain 이름(7절) | e2e(us) |
| `gpu_temp_c` | GPU 번호(`"0"`) | 온도(C) |
| `thermal_c` | thermal zone 이름 | 온도(C) |

- 이름이 `_us`로 끝나는 지연 규칙은 항목마다 `stat`으로 window의 어느 통계를 볼지 고른다. `mean`, `p50`, `p90`, `p99`, `p999`, `max` 중 하나이고 생략하면 `p99`다. 다른 규칙에 `stat`을 쓰면 거절한다. 주기가 낮은 토픽은 window마다 표본이 적어서(10 Hz, 1 s window면 약 10개) p99가 사실상 `max`다.
- 예전 이름(`callback_p99_us`, `topic_hop_p99_us`, `topic_age_p99_us`, `chain_e2e_p99_us`)은 새 이름과 `stat: p99`로 바꾸라는 오류로 거절한다.
- `match`는 이름 전체에 맞는 정규식이다. 맞는 대상마다 상태를 하나 낸다.
- `topic_hz_min`은 값이 `warn`보다 작으면 WARN, `error`보다 작으면 ERROR다. 나머지 규칙은 값이 `warn`보다 크면 WARN, `error`보다 크면 ERROR다.
- 맞는 대상이 window에 없으면 그 항목은 STALE 상태 하나를 낸다. 대상은 있는데 값이 `-`(미측정)여도 STALE이다.
- `topic_age_us`는 메시지 앞 8 B가 시계 검사를 통과한 stamp일 때만 값이 있다. `header`로 시작하지 않는 메시지(`geometry_msgs/Twist` 등), 나이가 600 s를 넘거나 stamp가 1 s 넘게 미래인 메시지는 재지 않으므로 STALE이다. 센서 시계가 이 기기와 어긋나면 ERROR 대신 STALE이 된다.
- 상태 이름은 `orma <rule>: <target>`이고, 값(`value`, `warn`, `error`)은 key-value로 싣는다.
- 노드는 선택을 바꾸지 않는다. 볼 대상은 `orma node` 명령이나 rqt로 고르고, 대상 프로세스가 선택에 없으면 STALE이다.
- orma-collectd가 종료되면 노드도 종료된다. launch 파일은 2 s 뒤에 노드를 다시 실행한다.

## 10. rqt

```bash
rqt --standalone rqt_orma.plugin.Orma
```

- rqt 메뉴: Plugins > Introspection > orma
- CLI와 같은 orma-collectd에 연결되므로 선택, 기록, 상태를 공유한다.
- 플러그인을 닫아도 기록은 계속된다.
- Subscriptions 표의 `recv/pub %`는 `orma topic loss`의 `taken %`(이 window)이고, `seq lost`, `DDS lost`와 `evicted`는 `--loss`(Selection tab의 `loss`)의 값이다. Topics 표의 `msg size`는 `orma topic bw`의 `msg size`다. Topics 표의 `publisher QoS`와 Subscriptions 표의 `QoS`는 `orma topic info`의 값이다.
- Monitor tab의 Host tab과 Spans tab은 `orma top`, `orma span`과 같은 열을 보인다. Host tab에는 CPU별 사용률과 clock 표, 디스크 표, `/dev/shm`의 소유자별 표(Shared memory), 관측하지 않은 프로세스 표(Other processes, 첫 행은 `cpu by process`와 같다)가 있다. 다른 호스트를 볼 때도 Host tab의 값은 그 호스트의 값이다. GPU tab에는 엔진 표, 프로세스별 CUDA 표와 copy 메모리 종류 표(`orma node cuda`와 같은 열)도 있다. Processes tree에는 CUDA api, CUDA sync, futex 열이, Topics 표에는 DDS 열과 rmw publish 열이, Subscriptions 표에는 rmw take 열이, Threads 표에는 futex p99 열이 있다.
- Checks tab은 window마다 `orma check DIR`과 같은 규칙(5절)을 보고 어긋난 규칙, entity, 값을 보인다. 연결한 뒤 첫 window는 보지 않는다. `taken_over_published`는 모든 발행자를 보는지 알 수 없어 보지 않고, `long_window`는 설정한 window 길이와 비교한다. 어긋난 수가 tab 이름에 나온다.
- 창 아래의 표는 연결한 뒤의 알림(프로세스 시작과 끝, 시계 변화, 공유 메모리 손상, 경고)이다. 연결하기 전의 알림은 나오지 않는다.
- Recordings tab의 `Show`는 고른 기록의 `orma record show` 내용(entity, 경고, 기록 중의 알림)을 창으로 보인다.
- Selection tab의 `bandwidth`, `sched`, `malloc`, `pss`, `gpu`, `dds`, `rmw`, `futex`, `loss` 체크로 실시간 보기의 선택 수집을 활성화하고 비활성화한다. `Chains (--chain)` 칸은 CLI 형식의 chain을 공백으로 나눠 받고, 비우면 chain을 지운다.
- 기록 시작 form은 `orma record`의 옵션과 같은 칸을 가진다. 선택 수집 아홉 개의 체크, `All (--full)` 버튼, `--chain`, `--latest-node` 칸(공백으로 구분)이 있다.
  - 손대지 않은 칸은 보내지 않는다. 그러면 orma-collectd가 `orma record`에서 그 옵션을 생략했을 때와 같은 값을 쓴다(5절의 기본값). 디렉터리와 이름 칸이 비면 기본 위치와 이름이고, 한도 칸의 `default`도 같다.
  - 선택 수집 체크는 세 상태다. 처음에는 반만 체크되어 있고, 이것은 orma-collectd의 기본(`sched`는 ormad가 있으면 켬, 나머지는 끔)이다. 체크하면 켜고, 비우면 끈다.

## 11. ormad 단독

orma-collectd 없이 콜백 표만 보는 경우에 사용한다. 서비스와 별개로 실행된다.

```bash
sudo install/orma_daemon/bin/ormad --pid PID|--all [--interval 1] [--lib PATH]...
```

## 12. 다른 컴퓨터에서 보기(orma-relay)

다른 컴퓨터에서 이 호스트의 orma를 본다. 같은 망의 여러 호스트를 한 창에서 보고, 여러 호스트에서 기록을 한 번에 시작하고 중지한다.

보이는 호스트에서:

```bash
orma-relay [--name NAME] [--port 7470] [--no-mdns]
```

보는 컴퓨터에 ROS가 없으면(예: Mac) venv에 설치한다([install.md](install.md) 4절).

```bash
brew install python@3.12 graphviz
git clone https://github.com/nevlife/orma.git
python3.12 -m venv ~/orma-venv
~/orma-venv/bin/pip install ./orma/client/orma_cli ./orma/client/rqt_orma PySide6-Essentials zeroconf pydot
~/orma-venv/bin/orma-app
```

보는 컴퓨터에 ROS와 이 워크스페이스가 있으면 `ros2 run rqt_orma orma-app`으로 같은 창을 연다. rqt 안에서 보려면 `orma-ui`를 실행하고 위쪽 `host` 칸에서 호스트를 고른다. 여러 호스트는 rqt의 Plugins 메뉴에서 orma를 한 번 더 열어 본다. 고른 호스트는 rqt perspective에 저장된다.

| 항목 | 동작 |
| --- | --- |
| 호스트 찾기 | orma-relay가 mDNS(`_orma._tcp`)로 알린다. 같은 서브넷의 호스트가 orma-app의 목록과 rqt_orma의 `host` 칸에 표시된다(zeroconf 필요). orma-app은 mDNS로 찾은 호스트만 표시한다. 다른 서브넷이나 VPN 너머의 호스트는 rqt_orma의 `host` 칸에 `주소:포트`를 입력한다 |
| 중계 | orma-relay는 연결마다 그 호스트의 orma-collectd에 연결해 메시지를 그대로 전달한다. orma-collectd가 없으면 시작한다 |
| 기능 | 로컬 연결과 같다. 선택, 기록 시작과 중지, 상세 보기가 가능하다 |
| 기록 디렉터리 | 그 호스트의 절대 경로를 입력한다. 비우면 그 호스트의 기본 디렉터리다 |
| 인증 | 없다. 차량 내부망처럼 닫힌 망에서만 사용한다. 연결 가능한 누구나 기록을 시작하고 중지하는 것이 가능하다 |
| 호스트 이름 | 기본은 호스트 이름이다. 여러 호스트의 이름이 같으면(예: `localhost`) `--name`으로 구별한다 |

### orma-app

창 왼쪽은 mDNS로 찾은 호스트의 목록이고, 오른쪽은 목록에서 선택한 호스트의 화면이다. 오른쪽 화면은 그 호스트에서 실행한 `orma-ui`와 같다(Monitor, Graph, Recordings, Selection, 사건 표). 호스트를 처음 선택하면 연결하고, 다른 호스트를 선택했다가 돌아와도 연결을 유지한다. orma-app은 호스트를 저장하지 않는다.

| 열 | 내용 |
| --- | --- |
| 체크 | `Start recording...`, `Stop recording`이 적용되는 호스트 |
| connection | orma-relay와의 연결 상태 |
| recording | 그 호스트에서 진행 중인 기록의 이름과 경과 시간 |
| CPU % | 그 호스트 전체의 CPU 사용률. CPU 1개 기준 %이고 뒤의 수는 최대값(CPU 수 x 100)이다 |
| memory | 그 호스트의 메모리 사용률과 전체 크기 |
| last action | 마지막으로 보낸 기록 시작이나 중지의 결과 |

| 버튼 | 동작 |
| --- | --- |
| `Start recording...` | 기록 양식을 한 번 채우면 같은 옵션으로 체크한 호스트마다 기록을 시작한다. 기록 대상은 모든 프로세스다 |
| `Stop recording` | 체크한 호스트에서 이 orma-app이 시작한 기록 가운데 진행 중인 것을 모두 중지한다. 다른 클라이언트가 시작한 기록은 중지하지 않는다 |

- 기록은 각 호스트의 디렉터리에 저장된다.
- 목록의 CPU와 메모리는 수집 비용이 없다. orma-collectd가 `/proc`에서 읽고, 관측 대상에 프로브를 부착하지 않는다.
- 호스트를 선택하면 그 호스트의 모니터링이 시작되고 관측 대상에 수집 비용이 발생한다. 선택한 적이 있는 호스트만 해당한다.
- Graph 탭은 Graphviz의 `dot` 명령이 필요하다. 없으면 표시되지 않는다.
