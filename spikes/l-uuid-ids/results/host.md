# Host

- CPU: AMD Ryzen 9 3950X 16-Core Processor, 32 threads (shared host; other workloads were running, load average 15-20)
- RAM: 62 GiB; Docker storage driver: zfs on rpool/var/lib/docker (single NVMe, Sabrent Rocket 4.0 2TB, PCIe 4.0)
- Postgres: PostgreSQL 15.19 (Debian 15.19-1.pgdg12+2) on x86_64-pc-linux-gnu; image pinned in scripts/pg-up.sh
- Settings: checkpoint_timeout=1h, full_page_writes=on, maintenance_work_mem=1GB, max_parallel_maintenance_workers=4, max_wal_size=64GB, shared_buffers=4GB, synchronous_commit=on, wal_compression=off, wal_level=replica, work_mem=64MB
- No replica, no WAL archiving: every WAL byte is written once, locally.
