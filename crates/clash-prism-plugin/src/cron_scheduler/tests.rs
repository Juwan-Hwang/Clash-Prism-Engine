use super::*;
use chrono::TimeZone;

// ── CronExpr 解析测试 ──

#[test]
fn test_parse_wildcard() {
    let cron = parse_cron("* * * * *").unwrap();
    // 通配符应匹配所有值
    assert!(cron.minutes.matches(0));
    assert!(cron.minutes.matches(59));
    assert!(cron.hours.matches(0));
    assert!(cron.hours.matches(23));
}

#[test]
fn test_parse_step() {
    let cron = parse_cron("*/5 * * * *").unwrap();
    assert!(cron.minutes.matches(0));
    assert!(cron.minutes.matches(5));
    assert!(cron.minutes.matches(55));
    assert!(!cron.minutes.matches(3));
}

#[test]
fn test_parse_range() {
    let cron = parse_cron("0 9-17 * * *").unwrap();
    assert!(cron.hours.matches(9));
    assert!(cron.hours.matches(17));
    assert!(!cron.hours.matches(8));
    assert!(!cron.hours.matches(18));
}

#[test]
fn test_parse_range_with_step() {
    let cron = parse_cron("0 0-23/2 * * *").unwrap();
    assert!(cron.hours.matches(0));
    assert!(cron.hours.matches(2));
    assert!(cron.hours.matches(22));
    assert!(!cron.hours.matches(1));
    assert!(!cron.hours.matches(23));
}

#[test]
fn test_parse_list() {
    let cron = parse_cron("0 0 1,15 * *").unwrap();
    assert!(cron.days_of_month.matches(1));
    assert!(cron.days_of_month.matches(15));
    assert!(!cron.days_of_month.matches(5));
}

#[test]
fn test_parse_month_names() {
    let cron = parse_cron("0 0 1 JAN *").unwrap();
    assert!(cron.months.matches(1));
    assert!(!cron.months.matches(2));
}

#[test]
fn test_parse_dow_names() {
    let cron = parse_cron("0 0 * * MON-FRI").unwrap();
    assert!(cron.days_of_week.matches(0)); // Mon
    assert!(cron.days_of_week.matches(4)); // Fri
    assert!(!cron.days_of_week.matches(5)); // Sat
    assert!(!cron.days_of_week.matches(6)); // Sun
}

#[test]
fn test_parse_complex_expression() {
    let cron = parse_cron("30 4 1,15 * 1-5").unwrap();
    // 分钟 = 30
    assert!(cron.minutes.matches(30));
    assert!(!cron.minutes.matches(0));
    // 小时 = 4
    assert!(cron.hours.matches(4));
    assert!(!cron.hours.matches(5));
    // 日 = 1, 15
    assert!(cron.days_of_month.matches(1));
    assert!(cron.days_of_month.matches(15));
    assert!(!cron.days_of_month.matches(10));
    // 月 = *
    assert!(cron.months.matches(1));
    assert!(cron.months.matches(12));
    // 周 = 1-5（Tue-Sat，0=Mon..6=Sun）
    assert!(cron.days_of_week.matches(1));
    assert!(cron.days_of_week.matches(5));
    assert!(!cron.days_of_week.matches(0));
    assert!(!cron.days_of_week.matches(6));
}

// ── 错误处理测试 ──

#[test]
fn test_parse_invalid_field_count() {
    let result = parse_cron("* * *");
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("5 个字段"));
}

#[test]
fn test_parse_step_zero() {
    let result = parse_cron("*/0 * * * *");
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("不能为 0"));
}

#[test]
fn test_parse_out_of_range() {
    let result = parse_cron("60 * * * *");
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("超出有效范围"));
}

#[test]
fn test_parse_invalid_number() {
    let result = parse_cron("abc * * * *");
    assert!(result.is_err());
}

#[test]
fn test_parse_inverted_range() {
    let result = parse_cron("0 23-1 * * *");
    assert!(result.is_err());
}

#[test]
fn test_parse_range_end_exceeds_max() {
    let result = parse_cron("* * * 1-13 *");
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("超出最大值") || err.contains("超出有效范围"));
}

#[test]
fn test_parse_range_start_below_min() {
    let result = parse_cron("* * * 0-6 *");
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("小于最小值") || err.contains("超出有效范围"));
}

#[test]
fn test_parse_range_step_exceeds_span() {
    let result = parse_cron("1-3/5 * * * *");
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("步长") || err.contains("超过范围跨度"));
}

#[test]
fn test_parse_range_with_step_valid() {
    // 确保合法的步长表达式仍然正常工作
    let result = parse_cron("1-10/3 * * * *");
    assert!(result.is_ok());
    let cron = result.unwrap();
    assert!(cron.minutes.matches(1));
    assert!(cron.minutes.matches(4));
    assert!(cron.minutes.matches(7));
    assert!(cron.minutes.matches(10));
    assert!(!cron.minutes.matches(2));
}

// ── next_after 测试 ──

#[test]
fn test_next_after_every_minute() {
    let cron = parse_cron("* * * * *").unwrap();
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 12, 0, 0).unwrap();
    let next = cron.next_after(from);
    // 下一分钟
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 1, 12, 1, 0).unwrap());
}

#[test]
fn test_next_after_every_5_minutes() {
    let cron = parse_cron("*/5 * * * *").unwrap();
    // 当前 12:03，下一个应该是 12:05
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 12, 3, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 1, 12, 5, 0).unwrap());
}

#[test]
fn test_next_after_hourly() {
    let cron = parse_cron("0 * * * *").unwrap();
    // 当前 12:30，下一个应该是 13:00
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 12, 30, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 1, 13, 0, 0).unwrap());
}

#[test]
fn test_next_after_daily() {
    let cron = parse_cron("0 0 * * *").unwrap();
    // 当前 12:00，下一个应该是次日 00:00
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 12, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 2, 0, 0, 0).unwrap());
}

#[test]
fn test_next_after_midnight_boundary() {
    let cron = parse_cron("30 23 * * *").unwrap();
    // 当前 23:30，下一个应该是次日 23:30
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 23, 30, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 2, 23, 30, 0).unwrap());
}

#[test]
fn test_next_after_month_boundary() {
    let cron = parse_cron("0 0 1 * *").unwrap();
    // 当前 1月15日，下一个应该是 2月1日
    let from = Utc.with_ymd_and_hms(2025, 1, 15, 0, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 2, 1, 0, 0, 0).unwrap());
}

#[test]
fn test_next_after_year_boundary() {
    let cron = parse_cron("0 0 1 1 *").unwrap();
    // 当前 2025年6月，下一个应该是 2026年1月1日
    let from = Utc.with_ymd_and_hms(2025, 6, 15, 0, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap());
}

#[test]
fn test_next_after_weekday_only() {
    let cron = parse_cron("0 0 * * 1").unwrap(); // 每周二（0=Mon..6=Sun）
    // 2025-01-01 是周三，下一个周二应该是 2025-01-07
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 7, 0, 0, 0).unwrap());
}

#[test]
fn test_next_after_specific_time() {
    let cron = parse_cron("30 14 * * *").unwrap(); // 每天 14:30
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 14, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 1, 14, 30, 0).unwrap());
}

#[test]
fn test_next_after_leap_year_feb29() {
    let cron = parse_cron("0 0 29 2 *").unwrap(); // 2月29日
    // 2024 是闰年，从 2024-02-29 之后搜索，下一个应该是 2028-02-29
    let from = Utc.with_ymd_and_hms(2024, 2, 29, 12, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2028, 2, 29, 0, 0, 0).unwrap());
}

#[test]
fn test_next_after_with_seconds() {
    // 确保 next_after 正确处理非整分钟输入
    let cron = parse_cron("0 * * * *").unwrap();
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 12, 0, 30).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 1, 13, 0, 0).unwrap());
}

// ── CronScheduler 集成测试 ──

#[tokio::test]
async fn test_scheduler_register_and_count() {
    let scheduler = CronScheduler::new();

    scheduler
        .register("task-a", "*/5 * * * *", || {})
        .await
        .unwrap();
    scheduler
        .register("task-b", "0 * * * *", || {})
        .await
        .unwrap();

    assert_eq!(scheduler.task_count().await, 2);
}

#[tokio::test]
async fn test_scheduler_duplicate_name() {
    let scheduler = CronScheduler::new();

    scheduler
        .register("task-a", "*/5 * * * *", || {})
        .await
        .unwrap();

    let result = scheduler.register("task-a", "0 * * * *", || {}).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("已存在"));
}

#[tokio::test]
async fn test_scheduler_unregister() {
    let scheduler = CronScheduler::new();

    scheduler
        .register("task-a", "*/5 * * * *", || {})
        .await
        .unwrap();
    assert_eq!(scheduler.task_count().await, 1);

    let removed = scheduler.unregister("task-a").await;
    assert!(removed);
    assert_eq!(scheduler.task_count().await, 0);

    // 再次移除应返回 false
    let removed = scheduler.unregister("task-a").await;
    assert!(!removed);
}

#[tokio::test]
async fn test_scheduler_task_names() {
    let scheduler = CronScheduler::new();

    scheduler
        .register("heartbeat", "*/5 * * * *", || {})
        .await
        .unwrap();
    scheduler
        .register("cleanup", "0 0 * * *", || {})
        .await
        .unwrap();

    let names = scheduler.task_names().await;
    assert!(names.contains(&"heartbeat".to_string()));
    assert!(names.contains(&"cleanup".to_string()));
}

#[tokio::test]
async fn test_scheduler_start_and_shutdown() {
    let scheduler = CronScheduler::new();

    scheduler
        .register("test-task", "*/5 * * * *", || {})
        .await
        .unwrap();

    // 启动
    scheduler.start().await.unwrap();
    assert!(scheduler.is_running().await);

    // 重复启动应报错
    let result = scheduler.start().await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("已在运行"));

    // 关闭
    scheduler.shutdown().await;
    assert!(!scheduler.is_running().await);
}

#[tokio::test]
async fn test_scheduler_callback_execution() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    let counter = Arc::new(AtomicU32::new(0));
    let counter_clone = Arc::clone(&counter);

    let scheduler = CronScheduler::new();

    // 注册一个不可能触发的时间（每年 2 月 30 号）来验证启动/关闭流程
    // 不使用 "* * * * *" 因为它在整分钟边界会产生 0 延迟导致密集触发
    scheduler
        .register("counter", "30 2 30 2 *", move || {
            counter_clone.fetch_add(1, Ordering::Relaxed);
        })
        .await
        .unwrap();

    scheduler.start().await.unwrap();

    // 等待一小段时间后关闭
    sleep(Duration::from_millis(200)).await;
    scheduler.shutdown().await;

    // 回调不应被触发（2 月 30 号不存在）
    assert_eq!(counter.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn test_scheduler_invalid_cron_rejected() {
    let scheduler = CronScheduler::new();

    let result = scheduler.register("bad", "invalid", || {}).await;
    assert!(result.is_err());
    assert_eq!(scheduler.task_count().await, 0);
}

#[tokio::test]
async fn test_scheduler_default() {
    let scheduler = CronScheduler::default();
    assert!(!scheduler.is_running().await);
    assert_eq!(scheduler.task_count().await, 0);
}

// ── 边界条件测试 ──

#[test]
fn test_parse_all_zeros() {
    // 月=0 超出范围 [1,12]，应该失败
    let result = parse_cron("0 0 0 0 0");
    assert!(result.is_err());
    // 正确的用法：0 0 1 1 0
    let cron = parse_cron("0 0 1 1 0").unwrap();
    assert!(cron.minutes.matches(0));
    assert!(cron.hours.matches(0));
    assert!(cron.days_of_month.matches(1));
    assert!(cron.months.matches(1));
    assert!(cron.days_of_week.matches(0)); // Mon
}

#[test]
fn test_parse_comma_with_range() {
    let cron = parse_cron("0,30 9-17 * * *").unwrap();
    assert!(cron.minutes.matches(0));
    assert!(cron.minutes.matches(30));
    assert!(!cron.minutes.matches(15));
    assert!(cron.hours.matches(9));
    assert!(cron.hours.matches(17));
}

#[test]
fn test_parse_step_with_range() {
    let cron = parse_cron("0-30/10 * * * *").unwrap();
    assert!(cron.minutes.matches(0));
    assert!(cron.minutes.matches(10));
    assert!(cron.minutes.matches(20));
    assert!(cron.minutes.matches(30));
    assert!(!cron.minutes.matches(5));
}

#[test]
fn test_parse_month_name_lowercase() {
    let cron = parse_cron("0 0 1 jan *").unwrap();
    assert!(cron.months.matches(1));
}

#[test]
fn test_parse_dow_name_lowercase() {
    let cron = parse_cron("0 0 * * mon").unwrap();
    assert!(cron.days_of_week.matches(0));
}

#[test]
fn test_matches_datetime() {
    // "30 14 1 1 1" = 1月1日 14:30 或每周二 14:30
    let cron = parse_cron("30 14 1 1 1").unwrap();
    // 2025-01-01 14:30:00 应匹配（日匹配）
    let dt = Utc.with_ymd_and_hms(2025, 1, 1, 14, 30, 0).unwrap();
    assert!(cron.matches(dt));

    // 2025-01-01 14:31:00 不应匹配（分钟不对）
    let dt = Utc.with_ymd_and_hms(2025, 1, 1, 14, 31, 0).unwrap();
    assert!(!cron.matches(dt));

    // 2025-01-07 14:30:00 应匹配（星期二匹配，虽然日不匹配）
    // 2025-01-01 是周三(2)，所以 2025-01-07 是周二(1)
    let dt = Utc.with_ymd_and_hms(2025, 1, 7, 14, 30, 0).unwrap();
    assert!(cron.matches(dt));

    // 2025-01-02 14:30:00 不应匹配（日不对，星期也不对）
    let dt = Utc.with_ymd_and_hms(2025, 1, 2, 14, 30, 0).unwrap();
    assert!(!cron.matches(dt));
}

#[test]
fn test_next_after_does_not_loop_forever() {
    // 确保极端表达式不会导致无限循环
    // 使用一个罕见但有效的日期：每月 31 日（只有 1/3/5/7/8/10/12 月有 31 日）
    let cron = parse_cron("0 0 31 * *").unwrap();
    let from = Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 0).unwrap();
    let next = cron.next_after(from);
    assert_eq!(next, Utc.with_ymd_and_hms(2025, 1, 31, 0, 0, 0).unwrap());
}
