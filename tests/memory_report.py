"""Summarize a DeskCapsule observer CSV and isolated Edge log without touching the desktop."""
import csv
import re
import sys
import time
from datetime import datetime, timedelta
from pathlib import Path
from statistics import median


def trend(values):
    # Compare 5-minute medians to reduce noise. Use the final half to check plateaus.
    buckets = {}
    for minutes, value in values:
        buckets.setdefault(int(minutes // 5), []).append(value)
    points = [(k / 12, median(v)) for k, v in buckets.items() if len(v) >= 5]
    if len(points) < 12:
        return '待采样'
    def slope(data):
        return median((y2-y1)/(x2-x1) for i,(x1,y1) in enumerate(data)
                      for x2,y2 in data[i+1:])
    return f'{slope(points):+.2f} / {slope(points[len(points)//2:]):+.2f}'


def render(folder):
    with (folder / 'runtime.csv').open(encoding='utf-8-sig', newline='') as f:
        rows = list(csv.DictReader(f))
    valid = [r for r in rows if r.get('status') == 'ok' and int(r['processes']) > 0]
    if not valid:
        raise ValueError('No complete samples')
    dates = [datetime.fromisoformat(re.sub(r'(\.\d{6})\d+', r'\1', r['time'])) for r in valid]
    mins = [(t-dates[0]).total_seconds()/60 for t in dates]
    stopped = (rows[-1].get('status') or '').startswith('exit')
    done = stopped or mins[-1] >= 1440
    stale = datetime.now().astimezone() - dates[-1] > timedelta(minutes=3)
    status = '进程已退出，采样提前结束' if stopped else '完成' if done else '采样中断' if stale else '采样中'
    changes = sum(a['members'] != b['members'] for a,b in zip(valid, valid[1:]))
    gap = max((b-a for a,b in zip(mins,mins[1:])), default=0)
    lines = ['# DeskCapsule 长时间稳定性测试', '',
             f"**{status}**　PID {valid[0]['pid']}　有效样本 {len(valid)}/{len(rows)}",
             f"\n{dates[0]:%Y-%m-%d %H:%M:%S} 至 {dates[-1]:%Y-%m-%d %H:%M:%S}，共 {mins[-1]:.1f} 分钟。",
             f'\n进程成员变化 {changes} 次，最长采样间隔 {gap:.1f} 分钟。子进程变化、睡眠和用户操作均可能改变曲线。',
             '', '| 指标 | 起始 | 当前 | 最低 | 最高 | 变化 | 每小时趋势（全段 / 后半段） |',
             '|---|---:|---:|---:|---:|---:|---:|']
    for key, label in [('PrivateMemorySize64','私有内存 MiB'),('WorkingSet64','工作集 MiB'),
                       ('Handles','句柄'),('threads','线程')]:
        for name in ['主程序','子进程合计','整个进程树']:
            values = []
            for r in valid:
                main, total = int(r['main_'+key]), int(r[key])
                x = main if name=='主程序' else total-main if name=='子进程合计' else total
                values.append(x / (1048576 if key.endswith('64') else 1))
            lines.append(f'| {name} {label} | {values[0]:.2f} | {values[-1]:.2f} | {min(values):.2f} | {max(values):.2f} | {values[-1]-values[0]:+.2f} | {trend(zip(mins,values))} |')
    lines += ['', '趋势取 5 分钟分组中位数的两两斜率中位数，至少需 12 组。工作集会受系统换页影响，优先观察私有内存。']
    if changes or gap > 3:
        lines.append('\n采样期间出现进程变化或间断，需分段复核，整体趋势仅供参考。')
    if mins[-1] >= 60:
        for label, field in [('主程序','main_PrivateMemorySize64'),('进程树','PrivateMemorySize64')]:
            nums = [int(r[field])/1048576 for r in valid]
            groups = [median(nums[i:i+20]) for i in range(0,len(nums)-19,20)]
            if len(groups)>=6:
                rising = sum(b>a for a,b in zip(groups,groups[1:]))/(len(groups)-1)
                signal = '有持续增长迹象，需结合负载和堆快照排查' if rising>=0.7 and groups[-1]>groups[0] else '未发现一致的持续增长模式'
                lines.append(f'\n{label}每 20 个样本的私有内存中位数，首尾相差 {groups[-1]-groups[0]:+.2f} MiB，{rising:.0%} 的相邻组上升。{signal}。')
    log = (folder/'ui.log').read_text(encoding='utf8',errors='replace')
    samples = [tuple(map(int,m)) for m in re.findall(r'cycle (\d+) nodes, listeners, heap bytes \((\d+), (\d+), (\d+)\)',log)]
    if samples:
        lines += ['','## 隔离 Edge 界面压力测试', '', '每 10 轮先触发垃圾回收。这里的 JS 堆独立于正在使用的桌面进程。',
                  '', '| 开合轮次 | DOM 节点 | 监听器 | 回收后 JS 堆 MiB |', '|---:|---:|---:|---:|']
        for n,d,l,h in samples:
            if n%100 == 0 or n==10 or n==samples[-1][0]:
                lines.append(f'| {n} | {d} | {l} | {h/1048576:.3f} |')
        if len(samples)>10:
            last=samples[-1]
            lines.append(f'\n最近 100 轮回收后堆变化 {(last[3]-samples[-11][3])/1048576:+.3f} MiB。')
        if (folder/'ui.err').stat().st_size:
            lines.append('\n测试产生了错误输出，请核对 ui.err。')
        elif 'partial restore synced []' in log:
            lines.append('\n界面脚本全部检查通过。')
    lines += ['', '此报告反映测量趋势。持续增长值得调查，单靠工作集或内存上升无法确认泄漏。']
    target=folder/'report.md'
    temp=folder/'report.tmp'
    temp.write_text('\n'.join(lines)+'\n',encoding='utf-8-sig')
    temp.replace(target)
    return done


if __name__ == '__main__':
    directory = Path(sys.argv[1])
    deadline = time.time()+25*3600
    while True:
        try:
            if render(directory):
                break
        except (OSError, ValueError) as exc:
            print(exc, file=sys.stderr, flush=True)
        if '--watch' not in sys.argv or time.time()>=deadline:
            break
        time.sleep(30)
