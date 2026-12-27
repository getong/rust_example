
import { type JSX, Text, View } from "nsh";
import { Input } from "nsh/base";


export function Button(props: { title: string; variant?: "primary" | "danger"; onPress?: () => void }) {
  return (
    <View
      role="button"
      accessibilityLabel={props.title}
      onPress={props.onPress}
      class={
        props.variant === "danger"
          ? "items-center rounded-lg bg-destructive px-4 py-3 active:opacity-80"
          : "items-center rounded-lg bg-primary px-4 py-3 active:opacity-80"
      }
    >
      <Text class={props.variant === "danger" ? "font-semibold text-destructive-foreground" : "font-semibold text-primary-foreground"}>{props.title}</Text>
    </View>
  );
}


export function Card(props: { title?: string; children: JSX.Element }) {
  return (
    <View class="gap-3 rounded-xl border border-border bg-card p-4">
      <If when={props.title}>
        <Text class="text-[17px] font-semibold text-card-foreground">{props.title}</Text>
      </If>
      {props.children}
    </View>
  );
}


export function TextField(props: { label: string; value?: string; placeholder?: string; onChange?: (text: string) => void }) {
  return (
    <View class="gap-1">
      <Text class="text-sm text-muted-foreground">{props.label}</Text>
      <Input
        value={props.value}
        placeholder={props.placeholder}
        onChange={({ value }) => props.onChange?.(value)}
        class="min-h-11 rounded-lg border border-input bg-background px-3 text-base text-foreground focus:border-ring"
      />
    </View>
  );
}


export function Stepper(props: { value: number; min: number; max: number; onChange: (value: number) => void }) {
  const step = (by: number) => props.onChange(Math.min(props.max, Math.max(props.min, props.value + by)));
  const button = (label: string, name: string, by: number) => (
    <View
      role="button"
      accessibilityLabel={name}
      onPress={() => step(by)}
      class="size-10 items-center justify-center rounded-lg bg-muted active:opacity-80"
    >
      <Text class="text-xl font-semibold text-foreground">{label}</Text>
    </View>
  );
  return (
    <View class="flex-row items-center gap-3">
      {button("−", "Decrease", -1)}
      <Text class="min-w-12 text-center font-medium text-foreground">{`${props.value}`}</Text>
      {button("+", "Increase", 1)}
    </View>
  );
}
