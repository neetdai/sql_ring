//! 行视图与行解码。
//!
//! 执行层产出的原始行通过 [`RowView`] 暴露，业务类型实现 [`Deserialize`] 把一行解码成
//! 自身。`'row` 绑定行缓冲的借用生命周期：拥有所有权的类型在解码时复制，借用类型则借用
//! 该缓冲，因此行视图必须在解码期间存活。
//!
//! # 线程模型
//!
//! 行视图不要求 `Send`，它借用执行器/游标拥有的缓冲，必须与执行器留在同一线程上。

use crate::Result;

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

/// 把一行视图解码为业务类型。
///
/// `'row` 是行缓冲的借用生命周期；需要所有权的类型使用 `to_owned()` 等复制数据。
pub trait Deserialize<'row>: Sized {
    /// 从一行中解码 `Self`。
    ///
    /// # Errors
    ///
    /// 缺少必需列、列类型不匹配或值无法表示时返回 [`crate::Error`]。
    fn deserialize<R: RowView + ?Sized>(row: &'row R) -> Result<Self>;
}
