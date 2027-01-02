//! 行视图与 serde 行反序列化。
//!
//! 执行层产出的原始行通过 [`RowView`] 暴露；核心提供一个 serde [`Deserializer`] 适配器，
//! 把一行当作“列名 -> 列值”的 map 交给 serde。业务类型只需
//! `#[derive(serde::Deserialize)]`，不再有自定义的行解码 trait。
//!
//! # 生命周期
//!
//! 行视图必须借用驱动 / 游标拥有的行缓冲；`fetch_*` 返回的目标类型需要拥有数据
//! （serde 的 `DeserializeOwned`）。借用行缓冲的目标类型只能在行视图存活期间使用，不能
//! 直接从 fetch 返回。
//!
//! # 线程模型
//!
//! 行视图不要求 `Send`，它借用执行器 / 游标拥有的缓冲，必须与执行器留在同一线程上。

use serde::de::{DeserializeSeed, Deserializer, MapAccess, Visitor};

pub use serde::Deserialize;
pub use serde::de::DeserializeOwned;

use crate::{Error, Result};

/// 从行缓冲借用的单个列值。
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ValueRef<'row> {
    /// SQL `NULL`。
    Null,
    /// 有符号整数。
    Integer(i64),
    /// 浮点数。
    Real(f64),
    /// 文本；生命周期绑定行缓冲。
    Text(&'row str),
    /// 二进制；生命周期绑定行缓冲。
    Blob(&'row [u8]),
}

/// 单行视图。
///
/// 实现者通常是驱动侧的原始行类型；它持有或借用行数据，列值以 [`ValueRef`] 借出。
/// 下标访问与按名字访问必须返回相同的值。
pub trait RowView {
    /// 列数。
    fn column_count(&self) -> usize;

    /// 第 `index` 列的名字；没有该列时返回 `None`。
    fn column_name(&self, index: usize) -> Option<&str>;

    /// 第 `index` 列的值；没有该列时返回 `None`。
    fn get(&self, index: usize) -> Option<ValueRef<'_>>;

    /// 按列名取值；没有该列时返回 `None`。
    fn get_by_name(&self, name: &str) -> Option<ValueRef<'_>> {
        for index in 0..self.column_count() {
            if self.column_name(index) == Some(name) {
                return self.get(index);
            }
        }
        None
    }
}

/// 把原始行按 serde 规则解码为目标类型。
pub(crate) fn from_row<'de, R, T>(row: &'de R) -> Result<T>
where
    R: RowView + ?Sized,
    T: Deserialize<'de>,
{
    T::deserialize(RowDeserializer::new(row))
}

/// 把 [`RowView`] 适配为 serde 的 map 反序列化器。
struct RowDeserializer<'de, R: RowView + ?Sized> {
    row: &'de R,
}

impl<'de, R: RowView + ?Sized> RowDeserializer<'de, R> {
    fn new(row: &'de R) -> Self {
        Self { row }
    }
}

impl<'de, R: RowView + ?Sized> Deserializer<'de> for RowDeserializer<'de, R> {
    type Error = Error;

    fn deserialize_any<V>(self, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        self.deserialize_map(visitor)
    }

    fn deserialize_map<V>(self, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        visitor.visit_map(RowMapAccess::new(self.row))
    }

    fn deserialize_struct<V>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        self.deserialize_map(visitor)
    }

    fn deserialize_option<V>(self, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V>(self, _name: &'static str, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct enum identifier ignored_any
    }
}

/// 行 map 的列名 / 列值迭代器。
struct RowMapAccess<'de, R: RowView + ?Sized> {
    row: &'de R,
    index: usize,
    current: Option<usize>,
}

impl<'de, R: RowView + ?Sized> RowMapAccess<'de, R> {
    fn new(row: &'de R) -> Self {
        Self {
            row,
            index: 0,
            current: None,
        }
    }
}

impl<'de, R: RowView + ?Sized> MapAccess<'de> for RowMapAccess<'de, R> {
    type Error = Error;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>>
    where
        K: DeserializeSeed<'de>,
    {
        let row: &'de R = self.row;
        if self.index >= row.column_count() {
            return Ok(None);
        }
        let index = self.index;
        self.index += 1;
        let name = row
            .column_name(index)
            .ok_or_else(|| Error::Decode(format!("第 {index} 列缺少列名")))?;
        let key: serde::de::value::StrDeserializer<'de, Error> =
            serde::de::value::StrDeserializer::new(name);
        self.current = Some(index);
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value>
    where
        V: DeserializeSeed<'de>,
    {
        let index = self
            .current
            .take()
            .ok_or_else(|| Error::Decode("在读取列名之前请求了列值".into()))?;
        let row: &'de R = self.row;
        let value = row
            .get(index)
            .ok_or_else(|| Error::Decode(format!("第 {index} 列缺少列值")))?;
        seed.deserialize(ValueDeserializer::new(value))
    }
}

/// 单个列值的 serde 反序列化器。
struct ValueDeserializer<'de> {
    value: ValueRef<'de>,
}

impl<'de> ValueDeserializer<'de> {
    fn new(value: ValueRef<'de>) -> Self {
        Self { value }
    }
}

impl<'de> Deserializer<'de> for ValueDeserializer<'de> {
    type Error = Error;

    fn deserialize_any<V>(self, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        match self.value {
            ValueRef::Null => visitor.visit_unit(),
            ValueRef::Integer(value) => visitor.visit_i64(value),
            ValueRef::Real(value) => visitor.visit_f64(value),
            ValueRef::Text(value) => visitor.visit_borrowed_str(value),
            ValueRef::Blob(value) => visitor.visit_borrowed_bytes(value),
        }
    }

    fn deserialize_option<V>(self, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        match self.value {
            ValueRef::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_bool<V>(self, visitor: V) -> Result<V::Value>
    where
        V: Visitor<'de>,
    {
        match self.value {
            ValueRef::Integer(0) => visitor.visit_bool(false),
            ValueRef::Integer(1) => visitor.visit_bool(true),
            _ => self.deserialize_any(visitor),
        }
    }

    serde::forward_to_deserialize_any! {
        i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct newtype_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use super::{RowView, ValueRef, from_row};

    struct TestRow;

    impl RowView for TestRow {
        fn column_count(&self) -> usize {
            4
        }

        fn column_name(&self, index: usize) -> Option<&str> {
            ["id", "name", "active", "score"].get(index).copied()
        }

        fn get(&self, index: usize) -> Option<ValueRef<'_>> {
            match index {
                0 => Some(ValueRef::Integer(7)),
                1 => Some(ValueRef::Text("alice")),
                2 => Some(ValueRef::Integer(1)),
                3 => Some(ValueRef::Null),
                _ => None,
            }
        }
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct TestModel {
        id: i64,
        name: String,
        active: Option<bool>,
        score: Option<f64>,
    }

    #[test]
    fn row_deserializes_through_serde() {
        let model = from_row::<TestRow, TestModel>(&TestRow).expect("row should deserialize");
        assert_eq!(
            model,
            TestModel {
                id: 7,
                name: "alice".into(),
                active: Some(true),
                score: None,
            }
        );
    }
}
