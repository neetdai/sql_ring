//! Configuration validation.

use std::time::Duration;

use sql_ring_core::{ConfigError, PoolConfig, ReuseStrategy};

#[test]
fn defaults_are_conservative() {
    let config = PoolConfig::default();
    assert_eq!(config.max_size(), 10);
    assert_eq!(config.min_idle(), 0);
    assert_eq!(config.acquire_timeout(), Some(Duration::from_secs(30)));
    assert_eq!(config.idle_timeout(), Some(Duration::from_secs(600)));
    assert_eq!(config.max_lifetime(), Some(Duration::from_secs(1800)));
    assert!(config.test_on_acquire());
    assert_eq!(config.reuse(), ReuseStrategy::Lifo);
}

#[test]
fn builder_overrides_every_setting() {
    let config = PoolConfig::builder()
        .max_size(3)
        .min_idle(1)
        .acquire_timeout(Duration::from_secs(2))
        .idle_timeout(Duration::from_secs(5))
        .max_lifetime(Duration::from_secs(60))
        .test_on_acquire(false)
        .reuse(ReuseStrategy::Fifo)
        .build()
        .expect("valid configuration");

    assert_eq!(config.max_size(), 3);
    assert_eq!(config.min_idle(), 1);
    assert_eq!(config.acquire_timeout(), Some(Duration::from_secs(2)));
    assert_eq!(config.idle_timeout(), Some(Duration::from_secs(5)));
    assert_eq!(config.max_lifetime(), Some(Duration::from_secs(60)));
    assert!(!config.test_on_acquire());
    assert_eq!(config.reuse(), ReuseStrategy::Fifo);
}

#[test]
fn disabling_timeouts_is_explicit() {
    let config = PoolConfig::builder()
        .without_acquire_timeout()
        .without_idle_timeout()
        .without_max_lifetime()
        .build()
        .unwrap();
    assert_eq!(config.acquire_timeout(), None);
    assert_eq!(config.idle_timeout(), None);
    assert_eq!(config.max_lifetime(), None);
}

#[test]
fn rejects_a_zero_sized_pool() {
    let error = PoolConfig::builder().max_size(0).build().unwrap_err();
    assert_eq!(error, ConfigError::MaxSizeZero);
}

#[test]
fn rejects_min_idle_above_max_size() {
    let error = PoolConfig::builder()
        .max_size(2)
        .min_idle(3)
        .build()
        .unwrap_err();
    assert_eq!(
        error,
        ConfigError::MinIdleExceedsMax {
            min_idle: 3,
            max_size: 2,
        }
    );
}

#[test]
fn rejects_zero_durations() {
    for (config, field) in [
        (
            PoolConfig::builder()
                .acquire_timeout(Duration::ZERO)
                .build(),
            "acquire_timeout",
        ),
        (
            PoolConfig::builder().idle_timeout(Duration::ZERO).build(),
            "idle_timeout",
        ),
        (
            PoolConfig::builder().max_lifetime(Duration::ZERO).build(),
            "max_lifetime",
        ),
    ] {
        assert_eq!(config.unwrap_err(), ConfigError::ZeroDuration { field });
    }
}

#[test]
fn errors_render_usefully() {
    let message = ConfigError::MinIdleExceedsMax {
        min_idle: 5,
        max_size: 1,
    }
    .to_string();
    assert!(message.contains('5') && message.contains('1'), "{message}");
}
