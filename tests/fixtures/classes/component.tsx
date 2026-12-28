// className="no"
/* clsx("no") */
const re = /className="no" ' `/g;
const generic = <T,>(x: T) => cn("«generic»");
type Size = Record<"no", "no">;
const button = cva("«base one»", {
  variants: {
    size: { sm: "«text-sm»", lg: ["«text-lg»", on && "«wide»"], no: null },
    "tone": { "no": cn("«inner»"), other: { ‹key›: "no" } },
  },
  compoundVariants: [{ size: "no", tone: ["no"], class: "«compound»" }, { size: "no", className: ["«named»"] }],
  defaultVariants: { size: "no", tone: "no" },
}, "no");
const newer = cva({ base: "«config base»", variants: { a: { true: "«t»" } } });
const card = tv({
  extend: other,
  base: ["«card»"],
  slots: { root: "«root»", item: ["«item»", "«more»"], },
  variants: { size: { sm: "«s»", lg: { root: "«root-lg»", item: "«item-lg»" } } },
  compoundVariants: [{ size: ["no"], class: { root: "«c-root»" } }],
  compoundSlots: [{ slots: ["no"], class: "«c-slot»" }],
  defaultVariants: { size: "no" },
}, { twMerge: "no" });
function cn(...inputs: ("no" | "nope")[]) { return twMerge(clsx(inputs)); }
class A { cn(a?: "no") {} }
cn<"no">("«typed»"); foo.cn("no"); foo("no"); cx.bind("no");
cn(
  "«a»", 'no' + x, "«b »c-" + x, x + "no« d»", "«e »" + x + "« f»", // "no"
  size === "no" ? "«g»" : "no" === size ? "«h»" : `«i ${j ? "«k»" : 'no-' + l} m-${n("no") || "no"} o»`,
  a && "«p»", "no" && b, a || "«q»", a ?? ("«r»"), !"no", typeof x === "no" && "«s»", ("no", "«t»"),
  { ‹u›: "no", "«v w»": x === "no", ‹x›, [`«y»`]: 1, z() { return "no" }, ...{ ‹spread›: 1 }, 1: "no" },
  [["«aa»", [b && "«ab»"]], ...(c ? ["«ac»"] : [])], x["no"], x("no"), new X("no"), tag`no`,
  "«ad»" as const, x as "no" | "nope", ("«ae»" satisfies string), "«af»"!, x as Foo<"no", "no">,
  ["«ag»", "«ah»"].filter(Boolean).join(" "), ["no", "no"].join("-"), "«ai»".trim(), "no".length, "no".includes(x),
  { sm: "«aj»", lg: x ? "«ak»" : "«al»" }[size], ({ sm: "«am»" } as const)[size], ["«an»", "«ao»"][i],
  () => "«ap»", (a: "no" = "no") => { return "no" }, x = "no", cn("«aq»") + "no", "no" in x, a / b, "«ar\"as»",
);
const view = (
  <NavLink className={({ isActive }) => (isActive ? "«on»" : "«off»")} title="class='no'" data-x={"no"}>
    don't // className="no" {"no"} {cn("«child»")} {/* "no" */}
    <p className="«one &amp; two»" class='«three
      four»' /> <></>
    <Select<Item> className={`«
      inner
    »`.trim()} render={() => <b className="«bold»">it's</b>} />
  </NavLink>
);
const shifted = 1<<g>>>0; const escaped = y.replace(/</g, "no"); cn("«after a shift»");
