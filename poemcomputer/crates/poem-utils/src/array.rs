//! 数组工具函数。
//!
//! 本模块对齐 TS `utils/array.ts`，提供数组操作工具。

/// 将数组分割为指定大小的块。
pub fn chunk<T: Clone>(arr: &[T], size: usize) -> Vec<Vec<T>> {
    if size == 0 {
        return vec![arr.to_vec()];
    }
    arr.chunks(size).map(|c| c.to_vec()).collect()
}

/// 获取数组的唯一值。
pub fn unique<T: Clone + PartialEq>(arr: &[T]) -> Vec<T> {
    let mut result = Vec::new();
    for item in arr {
        if !result.contains(item) {
            result.push(item.clone());
        }
    }
    result
}

/// 获取数组的交集。
pub fn intersection<T: Clone + PartialEq>(a: &[T], b: &[T]) -> Vec<T> {
    a.iter().filter(|item| b.contains(item)).cloned().collect()
}

/// 获取数组的差集。
pub fn difference<T: Clone + PartialEq>(a: &[T], b: &[T]) -> Vec<T> {
    a.iter().filter(|item| !b.contains(item)).cloned().collect()
}

/// 将数组扁平化一层。
pub fn flatten<T: Clone>(arr: &[Vec<T>]) -> Vec<T> {
    arr.iter().flat_map(|v| v.iter().cloned()).collect()
}

/// 将数组分组。
pub fn group_by<T: Clone, K: PartialEq>(arr: &[T], key_fn: impl Fn(&T) -> K) -> Vec<Vec<T>> {
    let mut groups: Vec<Vec<T>> = Vec::new();
    for item in arr {
        let key = key_fn(item);
        if let Some(group) = groups
            .iter_mut()
            .find(|g| !g.is_empty() && key_fn(&g[0]) == key)
        {
            group.push(item.clone());
        } else {
            groups.push(vec![item.clone()]);
        }
    }
    groups
}

/// 获取数组的第一个元素。
pub fn first<T>(arr: &[T]) -> Option<&T> {
    arr.first()
}

/// 获取数组的最后一个元素。
pub fn last<T>(arr: &[T]) -> Option<&T> {
    arr.last()
}

/// 判断数组是否为空。
pub fn is_empty<T>(arr: &[T]) -> bool {
    arr.is_empty()
}

/// 获取数组的长度。
pub fn len<T>(arr: &[T]) -> usize {
    arr.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunk() {
        assert_eq!(
            chunk(&[1, 2, 3, 4, 5], 2),
            vec![vec![1, 2], vec![3, 4], vec![5]]
        );
        assert_eq!(chunk(&[1, 2, 3], 0), vec![vec![1, 2, 3]]);
    }

    #[test]
    fn test_unique() {
        assert_eq!(unique(&[1, 2, 2, 3, 3, 3]), vec![1, 2, 3]);
    }

    #[test]
    fn test_intersection() {
        assert_eq!(intersection(&[1, 2, 3], &[2, 3, 4]), vec![2, 3]);
    }

    #[test]
    fn test_difference() {
        assert_eq!(difference(&[1, 2, 3], &[2, 3, 4]), vec![1]);
    }

    #[test]
    fn test_flatten() {
        assert_eq!(flatten(&[vec![1, 2], vec![3, 4]]), vec![1, 2, 3, 4]);
    }

    #[test]
    fn test_group_by() {
        let data = vec![1, 2, 3, 4, 5, 6];
        let groups = group_by(&data, |x| x % 2);
        assert_eq!(groups.len(), 2);
    }
}
