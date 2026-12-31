# Temporary: where the first photo is in Android's picker.
import re, sys
nodes = re.findall(r"<node [^>]*>", open(sys.argv[1]).read())
def find(test):
    for node in nodes:
        if test(node):
            a, b, c, d = map(int, re.search(r'bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', node).groups())
            print((a + c) // 2, (b + d) // 2)
            sys.exit()
find(lambda n: 'content-desc="Photo taken' in n)
find(lambda n: 'text="photo.jpg"' in n)
find(lambda n: "thumbnail" in n or "icon_thumb" in n)
find(lambda n: "item_root" in n)
sys.exit(1)
