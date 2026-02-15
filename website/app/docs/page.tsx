import fs from "fs";
import path from "path";
import { compileMDX } from "next-mdx-remote/rsc";
import rehypeAutolinkHeadings from "rehype-autolink-headings";
import rehypeSlug from "rehype-slug";
import remarkGfm from "remark-gfm";
import { mdxComponents } from "../../mdx-components";
import { bannerPath, DOCS_DIR, findDoc } from "../../lib/docs";

export default async function DocsIndex() {
  const doc = findDoc(["index"]);
  if (!doc) return null;

  const source = await fs.promises.readFile(doc.filePath, "utf8");
  const { content, frontmatter } = await compileMDX<{ title?: string }>({
    source,
    components: mdxComponents,
    options: {
      parseFrontmatter: true,
      mdxOptions: {
        remarkPlugins: [remarkGfm],
        rehypePlugins: [rehypeSlug, rehypeAutolinkHeadings],
      },
    },
  });

  let banner: React.ReactNode = null;
  const bannerFile = bannerPath();
  if (bannerFile) {
    const bannerSource = await fs.promises.readFile(bannerFile, "utf8");
    const compiled = await compileMDX({
      source: bannerSource,
      components: mdxComponents,
      options: {
        parseFrontmatter: false,
        mdxOptions: {
          remarkPlugins: [remarkGfm],
          rehypePlugins: [rehypeSlug],
        },
      },
    });
    banner = compiled.content;
  }

  return (
    <div className="space-y-6">
      {banner ? (
        <div className="rounded-2xl border border-indigo-400/20 bg-indigo-500/10 p-4 shadow-lg shadow-indigo-900/30 animate-fade-in">
          {banner}
        </div>
      ) : null}
      <article className="space-y-4 animate-fade-in">
        {frontmatter?.title ? <h1>{frontmatter.title}</h1> : <h1>Documentation</h1>}
        {content}
      </article>
    </div>
  );
}
