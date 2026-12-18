import { Column, Entity, OneToMany, PrimaryColumn } from "typeorm";
import { Order } from "./Order";

@Entity("customers")
export class Customer {
  @PrimaryColumn()
  id: string;

  @Column({ name: "email_address", unique: true })
  email: string;

  @Column({ nullable: true })
  phone?: string;

  @OneToMany(() => Order, (order) => order.customer)
  orders: Order[];
}
