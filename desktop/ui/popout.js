// 【アプリの外枠】OS の別の窓の名前（label）。
//
// 主の窓の window.open で開いた窓は、Rust の on_new_window が開いた順に popout-1, popout-2, …
// と名前を付ける（main.rs）。パネルの別の窓（layout.js）と、別の窓に出すダイアログ
// （dialogs.js）のどちらも window.open を使うので、数はここで一つに数える。

let count = 0;

/// 次に window.open で開く窓の名前。window.open の直前（同じ順）に呼ぶ。
export function nextPopoutLabel() {
  count += 1;
  return `popout-${count}`;
}
