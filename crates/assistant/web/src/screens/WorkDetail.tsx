/** The detail of one work item; `inSheet` when shown in the phone's bottom sheet. */
export function WorkDetail({ id, inSheet }: { id: string; inSheet?: boolean }) {
  return <div>Work item {id} {inSheet ? "(sheet)" : ""}</div>;
}
