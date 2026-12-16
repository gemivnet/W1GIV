"""The home page's social title (og:title, twitter:title) is its own title, as in <title>.

Material's social plugin writes the bare site name for the home page; this runs after it."""

import html
import re

from mkdocs.plugins import event_priority


@event_priority(-100)
def on_post_page(output, *, page, config):
    if not page.is_homepage or not page.meta.get("title"):
        return output
    title = html.escape(page.meta["title"], quote=True)
    return re.sub(
        r'(<meta (?:property|name)="(?:og|twitter):title" content=")[^"]*(")',
        lambda m: m.group(1) + title + m.group(2),
        output,
    )
