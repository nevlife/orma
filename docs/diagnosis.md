# 느려지거나 끊기는 원인 찾기

명령 출력만으로 원인 후보를 좁히고, 고친 뒤 전후를 비교하는 순서다. LLM과 스크립트가 그대로 따라 하도록 썼다. orma와 capa는 측정값을 보여 주고 원인을 판정하지 않는다. 판정은 이 문서의 표를 근거로 읽는 쪽이 한다.

이 문서는 `orma guide`로도 출력된다. capa는 스레드의 우선순위와 CPU를 정하는 별도 패키지다. 설치하지 않았으면 5절을 건너뛴다.

## 1. 순서

1. 기록한다. chain에는 입력부터 출력까지의 토픽을 순서대로 적는다.

   ```bash
   eval "$(orma env --method preload)"        # 노드를 시작할 셸에서, 노드보다 먼저
   ros2 launch <평소와 같이>
   orma record --all --loss --max-duration 60 -o before --chain main=/image,/objects,/path,/cmd
   ```

2. 요약을 읽는다: `orma analyze before --summary --json`
3. 처음 나빠진 단계 하나를 고른다(3절).
4. 그 단계의 스레드가 실행 중이었는지, CPU를 기다렸는지, 다른 것을 기다렸는지 나눈다(4절).
5. 하나만 고치고, 같은 조건으로 여러 번 기록해 `orma compare`로 비교한다(6절).

### chain을 모를 때

이미 있는 기록에 chain이 없어도 다시 기록할 필요가 없다. 기록에서 찾아 분석할 때 준다.

```bash
orma path --record before                       # 측정된 연결로 이어지는 chain 전부, 긴 것부터
orma path --record before /camera /controller   # 두 노드 사이만
orma analyze before --summary --json --chain main=/image,/objects,/path,/cmd
```

- 사용자가 말한 증상에 맞는 chain을 고른다. 말하지 않았으면 센서 토픽에서 시작해 제어 토픽으로 끝나는 가장 긴 것을 고르고, 그것을 골랐다고 답에 적는다.
- `no link was measured`가 붙은 노드에서 chain이 더 이어질 가능성이 있다. 노드가 stamp를 새로 찍고 타이머로 발행하면 입력과 출력이 이어진다는 증거가 기록에 없다. 그 노드까지와 그 뒤를 두 chain으로 나눠 분석하거나, 이어진다는 것을 코드로 확인한 뒤 `이름=T1,T2:first`로 잇는다.
- 실행 중인 시스템이면 `--record` 없이 `orma path /시작_노드 /끝_노드`를 사용한다.

## 2. 먼저 기록을 믿을 수 있는지 본다

`measurement`를 가장 먼저 읽는다. 아래에 해당하면 다른 값을 읽지 않고 다시 기록한다. 값이 일부 나와도 믿지 않는다.

| 값 | 뜻 | 조치 |
| --- | --- | --- |
| `not_measured`에 `shm_reader`가 있다 | 같은 사용자의 다른 orma-collectd가 그 프로세스를 읽는 동안의 이벤트가 없다 | `pgrep -af orma-collectd`로 찾아, 다른 사람의 것이 아니면 끝낸다 |
| `chains[].published`가 0이다 | 첫 토픽의 이름이 틀렸거나 발행자를 보지 못했다 | `orma path --record DIR`로 토픽 이름을 확인한다 |
| `events_lost.total`이 0이 아니다 | 잃은 이벤트가 있어 발행 수와 유실이 실제와 다를 가능성이 있다 | 기록 대상을 줄인다(`--node`, `--topic`) |
| `state`가 `finalized`가 아니다 | 기록이 중간에 끊겼다 | |

아래는 일부 값만 없는 것이다. 나머지는 그대로 읽는다.

| 값 | 읽을 수 없는 것 |
| --- | --- |
| `not_measured`에 `threads' wait_pct`가 있다 | 노드가 기록보다 먼저 끝났다. 4절의 1번과 2번을 가르지 못한다 |
| `not_measured`에 `callbacks`가 있다 | 콜백 시간. rclpy 노드는 `orma env`를 적용한 셸에서 시작해야 콜백이 기록된다 |
| `not_measured`에 `subscription loss`가 있다 | 그 토픽들의 유실 |

`null`은 측정하지 않은 값이고 `0`은 측정한 0이다. 둘을 같게 읽지 않는다.

## 3. 처음 나빠진 단계를 고른다

정상일 때의 기록이 있으면 먼저 비교한다. 시간이 많이 드는 단계와 나빠진 단계는 다르기 때문이다. `orma compare --before 정상 --after 문제 --json`에서 앞 단계보다 `diff_ns`가 처음 크게 늘어난 단계, 또는 `n`의 `after`가 처음 줄어든 단계를 고른다.

정상 기록이 없으면 `chains[].steps`를 위에서 아래로 읽는다. 뒤 단계는 앞 단계의 영향을 받으므로 처음 나빠진 단계만 본다.

| 증상 | 보는 값 | 고르는 단계 |
| --- | --- | --- |
| 처리량이 줄었다, 프레임이 빠진다 | `published`, 단계마다 `n` | `n`이 앞 단계(첫 단계는 `published`)보다 처음 크게 작아진 단계 |
| 늦다 | 단계마다 `p50_ns`, `p99_ns` | 앞 단계의 값을 뺀 차이가 가장 큰 단계. 가장 오래 걸리는 단계일 뿐이고, 나빠진 단계라는 뜻은 아니다 |
| 가끔 늦다 | `p99_ns`와 `p50_ns`의 차이 | 차이가 처음 커진 단계 |

- 초당 프레임 수는 `n / measurement.duration_s`다.
- 기록의 시작과 끝에 걸친 프레임 때문에 `n`은 1~2개 차이가 날 가능성이 있다.
- 단계의 시간은 모두 첫 토픽의 발행부터 센다. 한 단계가 쓴 시간은 바로 앞 단계와의 차이다.
- 단계의 토픽을 발행하는 노드가 그 단계의 노드다. 콜백 이름(`/detector sub /image`)에서 노드와 입력을 읽는다.

## 4. 그 단계의 스레드를 본다

`cpu.busiest_threads`에서 `nodes`에 그 단계의 노드가 있는 스레드를 찾고, 네 값을 읽는다. 모두 기록 시간에 대한 %다.

| 값 | 뜻 |
| --- | --- |
| `callback_pct` | 콜백 안에 있던 시간. 벽시계 시간이라 CPU를 빼앗긴 시간과 잠든 시간도 들어 있다 |
| `run_pct` | CPU에서 실행된 시간 |
| `wait_pct` | 실행할 준비가 됐지만 CPU를 받지 못한 시간 |
| `nodes` | 이 스레드가 콜백을 실행하는 노드 전부 |

위에서부터 처음 맞는 행을 고른다.

| 관찰 | 후보 | 조치 |
| --- | --- | --- |
| 1. `wait_pct`가 크다(10 이상이거나 `run_pct`와 비슷하다) | 같은 CPU의 다른 스레드가 먼저 실행된다 | `busiest_cpus`에서 100에 가까운 CPU를 찾고, CPU를 나누거나 우선순위를 정한다(5절) |
| 2. `wait_pct`가 `null`이 아니고, `callback_pct`가 `run_pct + wait_pct`의 두 배를 넘는다 | 콜백 안에서 잠든다: sleep, 서비스 응답, 파일, lock, GPU | 코드에서 기다리는 호출을 찾는다. lock은 `--futex`, GPU는 `--gpu`로 다시 기록해 확인한다 |
| 3. `nodes`가 둘 이상이거나 그 노드에 긴 콜백이 또 있고, 이 단계의 콜백은 전과 같다 | 한 스레드가 다른 콜백을 실행하는 동안 이 단계가 기다린다 | `callbacks.slowest_by_p99`에서 `busy_pct`가 큰 콜백을 찾아 다른 프로세스나 executor로 옮긴다. rclpy는 GIL 때문에 프로세스를 나눠야 한다 |
| 4. 이 단계의 토픽을 발행하는 콜백이 `timer`다 | 입력이 온 뒤 다음 타이머까지 기다린다. 평균 대기는 입력과 타이머 중 짧은 주기의 절반 정도이고, 입력이 타이머보다 잦으면 사이의 프레임은 노드 안에서 버려진다 | 콜백의 `hz`가 줄어든 처리량과 같은지 본다. 입력을 구독하는 콜백에서 바로 처리하거나 주기를 줄인다 |
| 5. `run_pct`가 `callback_pct`와 비슷하고, 이 단계의 콜백 시간이 길다 | 계산이 오래 걸린다 | 계산량을 줄이거나 나눈다. 우선순위로는 해결되지 않는다. 하는 일이 전과 같으면 CPU가 느려진 것이다: `<기록>/analysis/tails.csv`에서 그 콜백 행의 `cpu_mhz`와 `throttle`, 메모리 경쟁(7절) |
| 6. 모두 해당하지 않는다 | 전달이 늦다 | `orma analyze DIR --only transport`. `transport hop`에는 앞 콜백이 끝나기를 기다린 시간도 들어 있으므로, 1~5를 먼저 배제한다 |

- 스레드가 목록에 없으면 5번째까지에 들지 않은 것이다. 그 노드의 콜백은 `orma analyze DIR --only callbacks --node '/노드' --json`으로 본다.
- `wait_pct`가 `null`이면 1번과 2번을 가르지 못한다. `callback_pct`가 `run_pct`보다 큰 것이 잠든 것인지 CPU를 빼앗긴 것인지 알 수 없다. 노드가 살아 있는 동안 끝나게 다시 기록한다.
- 콜백이 입력의 주기보다 길면, 콜백 시간에 더해 앞 콜백이 끝나기를 기다리는 시간도 단계의 시간에 들어간다. 원인은 콜백이고 대기는 그 결과다.
- 우선순위(`schedule`)가 더 높은 다음 단계가 같은 CPU에 있으면, 결과를 발행한 순간 다음 단계가 먼저 실행된다. 그 시간이 앞 단계의 콜백 시간에 들어가 앞 단계가 실제보다 길어 보인다.
- `cpus`는 기록 중에 그 스레드가 실행된 것을 본 CPU다. 고정됐다는 뜻이 아니다. 고정 여부는 `taskset -pc TID`로 본다.
- `--only nodes`의 `cpu %`가 `wall_bound`면 CPU 사용률이 아니라 콜백의 벽시계 시간이다. CPU 사용은 `run_pct`로 읽는다.

### CPU가 100%가 아닌데 처리량이 줄었다

`host_pct`가 낮아도 처리량은 준다. `host_pct`는 CPU 하나를 100으로 센 합이고, 최댓값은 `cpus x 100`이다.

| 경우 | 보이는 것 |
| --- | --- |
| 스레드 하나가 한계다 | 그 스레드의 `run_pct`가 100에 가깝다. 스레드 하나는 CPU 하나만 사용하므로 다른 CPU가 비어 있어도 더 빨라지지 않는다 |
| CPU 하나가 한계다 | `cpus_over_90_pct`가 0이 아니고, 그 CPU에서 실행된 스레드의 `wait_pct`가 크다 |
| 기다리느라 비어 있다 | `callback_pct`는 100에 가까운데 `run_pct`와 `wait_pct`가 작다 |
| 느린 주기에 맞춰져 있다 | 줄어든 단계의 콜백이 `timer`이고, 처리량이 그 콜백의 `hz`와 같다 |

`busiest_cpus`는 기록 전체의 평균이다. 스레드가 여러 CPU를 옮겨 다니면 어느 CPU도 100에 가깝지 않다. 그래서 CPU보다 스레드의 `run_pct`를 먼저 본다.

### 유실과 끊긴 chain을 읽는 법

- 프레임이 줄어든 양은 `published`와 `n`의 차이로 센다. `subscription_loss`의 `lost`는 유실을 센 window(`windows_measured`)의 합이라 실제보다 작을 가능성이 있다.
- 유실은 결과인 경우가 많다. 콜백이 끝나기 전에 다음 메시지가 와서 큐를 넘은 것이다. 큐를 늘리면 유실은 줄고 지연은 늘어난다.
- `lost`는 큐에서 잃은 것만 센다. 노드가 받은 뒤 덮어쓰거나 버린 프레임은 `lost`가 0이어도 있다.
- `--loss` 없이 기록해도 `lost`는 나온다. 발행 뒤 5초 안에 받지 않은 메시지를 센 값이다. `options_off`의 `loss`는 DDS가 잃은 것과 큐에서 밀린 것을 나눈 값이 없다는 뜻이다.
- `broken`은 뒤 토픽의 발행 가운데 첫 토픽의 발행까지 이어지지 않은 수다. 빠진 프레임의 수가 아니다. 기록을 시작할 때 이미 지나가던 프레임 때문에 정상이어도 몇 개가 나온다.

## 5. 우선순위와 CPU를 정한다(capa)

4절에서 `wait_pct`가 큰 경우에만 효과가 있다. 우선순위는 CPU 시간을 늘리지 않고 누가 먼저 쓸지만 정하므로, 뒤로 밀린 쪽은 그만큼 늦어진다.

1. `orma capa-draft DIR -o chain.yaml`: 기록에서 본 노드로 체인 파일의 초안을 만든다.
2. 파일의 `TODO`를 정한다. `target`, `policy`, `priority`, `cpus`는 기록으로 알 수 없으므로 추측해 채우지 않고 시스템을 아는 사람에게 묻는다. `TODO`가 남은 파일은 capa가 거절하고, 처음 만난 하나만 알려 준다. 남은 것은 `grep -n TODO chain.yaml`로 본다.
3. `capa check chain.yaml --json`: 이 호스트에서 적용 가능한지 본다. `verdict`가 `refused`인 stage의 `Fail`부터 고친다.
4. `capa explain <finding>`: finding의 뜻, 확인할 명령, 고치는 방법, 관리자 권한이 필요한지를 보여 준다.
5. 노드가 capa로 stage를 적용하게 한다(capa `docs/api.md`). 파일만으로는 아무것도 바뀌지 않는다.
6. `capa status chain.yaml --json`: 실제 스레드에 적용됐는지 본다. `unbound`는 그 stage를 적용한 스레드가 없다는 뜻이다(노드가 실행되지 않았거나 capa를 호출하지 않는다). `state`가 `ok`여도 `unknown`이 0이 아니면 확인하지 못한 항목이 있다.

## 6. 고친 뒤 비교한다

```bash
for i in 1 2 3 4 5; do orma record --all --loss --max-duration 60 -o after --chain main=...; done
orma compare --before before --after after --json
```

- 실행마다 노드를 다시 시작한다. 같은 코드도 실행마다 값이 다르다.
- 한 번에 하나만 바꾼다. 부하와 입력도 같게 한다.
- `compare`는 chain의 시간만 비교한다. 콜백 시간과 스레드의 값은 기록마다 `orma analyze <기록> --summary --json`으로 본다. 기록이 여럿인 디렉터리를 주면 `analyze`는 목록을 출력하고 끝난다.
- `ranges_overlap`이 `true`면 차이가 실행 사이의 흔들림보다 크지 않다. `false`여도 실행이 두세 번뿐이면 우연일 가능성이 있다.
- 고친 단계의 뒤만 나아졌는지 본다. 고치지 않은 앞 단계나 다른 chain도 함께 바뀌었으면 다른 조건이 달라진 것이다.
- `options_differ`는 기록 옵션만 비교한다. 다른 프로그램의 부하는 실행마다의 `host_cpu_pct`와 `cpus_over_90_pct`로 비교한다. 두 묶음에서 다르면 고친 것의 효과가 아닐 가능성이 있다.

## 7. 이 도구로 알 수 없는 것

아래는 출력만으로 구분하지 못한다. 추측해 답하지 말고, 모른다고 적은 뒤 오른쪽 방법으로 확인한다.

| 알 수 없는 것 | 확인하는 방법 |
| --- | --- |
| 콜백이 잠든 이유가 sleep인지, 파일인지, 서비스인지 | 코드를 읽거나 `strace -f -p PID`, `perf trace` |
| 실행 시간이 늘어난 이유가 일이 많아진 것인지, 메모리 경쟁인지 | 입력 크기를 비교하고, 다른 프로그램을 멈춘 채 다시 기록한다. `perf stat -e cycles,instructions,cache-misses` |
| 콜백 한 번의 실행 시간과 CPU 대기 | ormad가 실행 중일 때 `callbacks.csv`의 `oncpu_ns`. 없으면 스레드 전체의 `run_pct`와 `wait_pct`만 있다 |
| 어느 스레드가 CPU를 가져갔는지 | `busiest_processes`는 후보일 뿐이다. `ps -eLo pid,tid,psr,cls,rtprio,pcpu,comm`으로 그 CPU의 스레드를 본다 |
| 가장 늦은 경우의 보장 | 기록의 최댓값은 그 기록에서 본 값이다. 다음 실행은 더 늦을 가능성이 있다 |
| 다른 호스트, orma를 적용하지 않은 프로세스 안의 일 | `not_measured`와 `orma record show DIR` |

## 8. 답에 적을 것

- 처음 나빠진 단계와 근거가 되는 값(필드 이름과 숫자)
- 원인 후보와, 그 후보를 고른 근거. 후보가 둘 이상이면 모두 적고 가르는 방법을 적는다
- 다음에 할 일 하나
- 측정하지 못한 것과 확인하지 않은 가정
